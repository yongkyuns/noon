//! Native FFmpeg file sinks over the existing capture consumer boundary.
//!
//! Both profiles use a trusted installed FFmpeg executable, never a browser or
//! shell. PNG bundles are lossless diagnostics; MP4 is SDR H.264/YUV420p. No output
//! is reported successful before EOF, encoder exit and destination publication.
mod audio;
mod blocking;
#[cfg(feature = "prepared-prefix")]
mod completed_prefix;
mod destination;
mod motion_blur;
mod prepared;
mod process;
mod session;
mod terminal_duration;

pub use blocking::{
    export_blocking_scene, export_blocking_scene_with_limits, BlockingFileExportError,
    BlockingSourceLimits,
};

#[cfg(feature = "prepared-prefix")]
pub use completed_prefix::export_completed_prefix_file;
pub use motion_blur::MotionBlur;
pub use prepared::{
    export_prepared_capture, PreparedCaptureLimits, PreparedCaptureManifest, PreparedCaptureSource,
    PreparedCaptureSourceKind, PreparedCaptureSummary, PreparedFrameOptions, PreparedFrameRate,
    PreparedPublication, PreparedSample, PreparedStop,
};
pub use session::{
    export_scene_file, export_scene_file_with_interrupt, export_session_file,
    SessionFileExportError,
};

use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use crate::{
    capture_frames, CaptureCancellation, CaptureOptions, CapturePixelFormat, CaptureRunError,
    CaptureSummary, CapturedFrame,
};
use destination::Destination;
use noon::integration::{ExportEndReason, ExportFrameOptions, ExportFrames, FrameRate};
use noon::{LiveContinuation, LiveProgram, RustHostCallbackTable};
use process::Encoder;

/// File or bundle created by the native FFmpeg output adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    /// One MP4 file encoded with FFmpeg and libx264.
    Mp4,
    /// A newly reserved bundle with committed frames/ and frames/timing.tsv.
    /// Uses FFmpeg's PNG encoder; no video codec or chroma subsampling is involved.
    PngSequence,
}

/// Output destination and encoder settings for a native file export.
#[derive(Clone, Debug)]
pub struct OutputOptions {
    /// Destination file for MP4 or new bundle directory for PNG frames.
    pub path: PathBuf,
    /// Output encoder and publication format.
    pub format: OutputFormat,
    /// FFmpeg executable. The default resolves `ffmpeg` on the process path.
    pub ffmpeg: PathBuf,
    /// Explicit atomic file replacement. PNG bundles never replace directories.
    pub overwrite: bool,
    /// MP4 constant-rate-factor quality (0..=51); ignored for lossless PNG.
    pub crf: u8,
    /// Per input-write / EOF-finalization deadline, not a limit on user callbacks.
    pub io_timeout: Duration,
    /// Shutter integration for finite native exports. None uses one sharp sample.
    pub motion_blur: Option<MotionBlur>,
}

impl OutputOptions {
    /// Configure MP4 export with CRF 18, a 30-second I/O timeout, and no overwrite.
    pub fn mp4(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            format: OutputFormat::Mp4,
            ffmpeg: "ffmpeg".into(),
            overwrite: false,
            crf: 18,
            io_timeout: Duration::from_secs(30),
            motion_blur: None,
        }
    }

    /// Configure lossless PNG export to a new bundle directory.
    pub fn png_sequence(path: impl Into<PathBuf>) -> Self {
        Self {
            format: OutputFormat::PngSequence,
            ..Self::mp4(path)
        }
    }

    fn require_single_sample(&self) -> io::Result<()> {
        if self.motion_blur.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "motion blur requires a finite native timeline or sealed SceneExecution",
            ));
        }
        Ok(())
    }

    fn validate(&self, rate: FrameRate, width: u32, height: u32) -> io::Result<()> {
        if width == 0
            || height == 0
            || self.crf > 51
            || self.io_timeout.is_zero()
            || self.io_timeout > Duration::from_secs(3600)
            || rate.numerator() > i32::MAX as u32
            || rate.denominator() > i32::MAX as u32
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid encoder dimensions, rate, quality or deadline",
            ));
        }
        if self.format == OutputFormat::Mp4
            && (!width.is_multiple_of(2) || !height.is_multiple_of(2))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "YUV420p needs even dimensions; use PNG for odd sizes",
            ));
        }
        if self.format == OutputFormat::PngSequence && self.overwrite {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "PNG output requires a new bundle directory",
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct FileExportSummary {
    pub capture: CaptureSummary,
    pub path: PathBuf,
    pub format: OutputFormat,
    pub encoder_diagnostics: String,
}

/// Export through the SAME shared timing, callbacks and production renderer.
///
/// MP4 preserves the integer rational grid and uses limited-range BT.709 YCbCr
/// derived from the renderer's sRGB-encoded, BT.709-primary RGB convention. The
/// sRGB transfer is preserved and tagged, not falsely retagged as BT.709 transfer.
/// PNG preserves all captured RGBA bytes. Both currently require opaque input.
///
/// Two reusable encoder buffers overlap input writes with subsequent capture.
/// Only owned pixels cross threads; source/callbacks stay on the owner thread.
/// Queue acceptance is not write completion: finalization drains every reply.
/// Cancellation/deadlines kill FFmpeg to unblock pipe writes. OS process reaping,
/// synchronous callbacks, filesystems and hostile executables are not preemptible.
///
/// The default MP4 publication cannot overwrite an existing path, including a
/// race after preflight. PNG reserves a new outer directory; frames/ appears only
/// when the complete sequence and timing manifest are ready. A crash may leave
/// an unmistakable .incomplete directory. Neither profile promises crash durability
/// of the final directory entry or atomicity against external directory mutation.
pub fn export_file<C: LiveContinuation>(
    program: &mut LiveProgram<C>,
    callbacks: &mut RustHostCallbackTable,
    frame_options: ExportFrameOptions,
    capture_options: CaptureOptions,
    output: OutputOptions,
) -> Result<FileExportSummary, FileExportError<C::Error>> {
    output
        .require_single_sample()
        .map_err(FileExportError::Output)?;
    // Live continuation audio needs its own qualified source/history contract.
    // Finite immutable plans use export_session_file; never silently drop audio.
    if output.format == OutputFormat::Mp4 && program.session().has_audio() {
        return Err(FileExportError::Output(io::Error::new(
            io::ErrorKind::Unsupported,
            "live-program MP4 audio is not supported; use a finite immutable session (#2263)",
        )));
    }
    capture_options
        .layout()
        .map_err(|e| FileExportError::Output(io::Error::other(e)))?;
    output
        .validate(
            frame_options.frame_rate,
            capture_options.width,
            capture_options.height,
        )
        .map_err(FileExportError::Output)?;
    // Validation does not resume or mutate the source. Do not create files for an
    // invalid run, nor discover a missing codec only after executing user code.
    {
        let _validation = ExportFrames::new(program, callbacks, frame_options)
            .map_err(|e| FileExportError::Capture(CaptureRunError::Sampling(e)))?;
    }
    if capture_options.cancellation.is_cancelled() {
        return Err(FileExportError::Capture(CaptureRunError::Cancelled));
    }
    if output.format == OutputFormat::PngSequence && frame_options.max_frames > i32::MAX as u64 {
        return Err(FileExportError::Output(io::Error::new(
            io::ErrorKind::InvalidInput,
            "PNG frame limit exceeds image2 numbering",
        )));
    }
    // Only a naturally completed, unpadded source has an exact terminal
    // endpoint. Video PTS restart at zero after start_frame: the MP4 duration
    // must be measured from that cropped source sample, not absolute scene zero.
    // Explicit frame-count/time limits and terminal holds keep their grid extent.
    let cancellation = capture_options.cancellation.clone();
    let mut sink = FileSink::new(
        output,
        frame_options.frame_rate,
        capture_options.width,
        capture_options.height,
        cancellation.clone(),
    )
    .map_err(FileExportError::Output)?;
    let capture = capture_frames(
        program,
        callbacks,
        frame_options,
        capture_options,
        |frame| sink.write(frame),
    )
    .map_err(FileExportError::Capture)?;
    if cancellation.is_cancelled() {
        return Err(FileExportError::Capture(CaptureRunError::Cancelled));
    }
    let source_duration = if frame_options.final_hold_seconds == 0.0
        && capture.sampling.reason == ExportEndReason::SourceEnd
    {
        capture
            .sampling
            .source_end
            .map(|end| end - capture.sampling.start_time)
    } else {
        None
    };
    let (path, format, encoder_diagnostics) = sink
        .finish_with_source_end(capture.sampling.frames, source_duration)
        .map_err(FileExportError::Output)?;
    Ok(FileExportSummary {
        capture,
        path,
        format,
        encoder_diagnostics,
    })
}

struct FileSink {
    // Encoder drops BEFORE its destination so an aborted process cannot keep
    // writing into a directory while the file owner is cleaning it up.
    encoder: Option<Encoder>,
    manifest: Option<BufWriter<File>>,
    destination: Option<Destination>,
    options: OutputOptions,
    rate: FrameRate,
    width: u32,
    height: u32,
    bytes: usize,
    frames: u64,
    failed: bool,
    cancellation: CaptureCancellation,
    audio_frames: Option<u64>,
}

impl FileSink {
    fn new(
        options: OutputOptions,
        rate: FrameRate,
        width: u32,
        height: u32,
        cancellation: CaptureCancellation,
    ) -> io::Result<Self> {
        Self::with_soundtrack(options, rate, width, height, cancellation, None)
    }

    fn with_soundtrack(
        options: OutputOptions,
        rate: FrameRate,
        width: u32,
        height: u32,
        cancellation: CaptureCancellation,
        mut soundtrack: Option<audio::Soundtrack<'_>>,
    ) -> io::Result<Self> {
        Self::with_staged_soundtrack(
            options,
            rate,
            width,
            height,
            cancellation,
            soundtrack
                .as_mut()
                .map(|source| source as &mut dyn audio::StagedSoundtrack),
        )
    }

    fn with_staged_soundtrack(
        mut options: OutputOptions,
        rate: FrameRate,
        width: u32,
        height: u32,
        cancellation: CaptureCancellation,
        soundtrack: Option<&mut dyn audio::StagedSoundtrack>,
    ) -> io::Result<Self> {
        options.validate(rate, width, height)?;
        check_publication_cancellation(&cancellation)?;
        if soundtrack.is_some() && options.format != OutputFormat::Mp4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "soundtrack output requires MP4",
            ));
        }
        if options.ffmpeg.components().count() > 1 && !options.ffmpeg.is_absolute() {
            options.ffmpeg = std::env::current_dir()?.join(&options.ffmpeg);
        }
        let bytes = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|v| v.checked_mul(4))
            .and_then(|v| usize::try_from(v).ok())
            .filter(|&v| v <= isize::MAX as usize)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "frame size overflow"))?;
        let destination = Destination::new(&options)?;
        // A real one-frame probe checks this installed build's codec, muxer and
        // required options. Its image is discarded; it is never an authored frame.
        let probe = destination.work.join("probe");
        fs::create_dir(&probe)?;
        if soundtrack.is_some() {
            audio::stage_probe(&probe)?;
        }
        let mut command = encoder_command(&options, rate, 2, 2, &probe, soundtrack.is_some());
        let mut encoder = Encoder::new(&mut command, 16, cancellation.clone(), options.io_timeout)?;
        encoder.write(&[0, 0, 0, 255].repeat(4))?;
        encoder.finish()?;
        fs::remove_dir_all(probe)?;
        let audio_frames = soundtrack.as_ref().map(|audio| audio.frames());
        if let Some(audio) = soundtrack {
            audio.stage(&destination.work, &cancellation)?;
        }
        let directory = if options.format == OutputFormat::PngSequence {
            destination.work.join("frames")
        } else {
            destination.work.clone()
        };
        let manifest = if options.format == OutputFormat::PngSequence {
            let mut file = BufWriter::new(File::create(directory.join("timing.tsv"))?);
            writeln!(
                file,
                "# noon-rgba8-v1 fps={}/{} width={} height={}",
                rate.numerator(),
                rate.denominator(),
                width,
                height
            )?;
            writeln!(
                file,
                "pts\tsource_index\trequested_time\tpublished_time\theld"
            )?;
            Some(file)
        } else {
            None
        };
        let encoder = Encoder::new(
            &mut encoder_command(
                &options,
                rate,
                width,
                height,
                &directory,
                audio_frames.is_some(),
            ),
            bytes,
            cancellation.clone(),
            options.io_timeout,
        )?;
        Ok(Self {
            encoder: Some(encoder),
            manifest,
            destination: Some(destination),
            options,
            rate,
            width,
            height,
            bytes,
            frames: 0,
            failed: false,
            cancellation,
            audio_frames,
        })
    }

    fn write(&mut self, frame: CapturedFrame<'_>) -> io::Result<()> {
        let result = (|| {
            // Both qualified capture profiles contain encoded SDR RGBA8. HDR
            // capture has already applied Reinhard and sRGB exactly once.
            // A future pixel format must make an explicit admission decision.
            let encoded_rgba = match frame.format {
                CapturePixelFormat::RendererRgba8UnormOpaque
                | CapturePixelFormat::LinearHdrSdrRgba8Opaque => frame.rgba,
            };
            if self.failed
                || frame.frame.pts != self.frames
                || frame.frame.source_sample.time_base() != self.rate.time_base()
                || frame.observation.requested_time != frame.frame.source_sample.authored_time()
                || !frame.observation.published_time.is_finite()
                || frame.observation.published_time < 0.0
                || frame.observation.published_time > frame.observation.requested_time
                || (!frame.frame.held
                    && frame.observation.published_time != frame.observation.requested_time)
                || frame.width != self.width
                || frame.height != self.height
                || encoded_rgba.len() != self.bytes
                || encoded_rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 255)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "invalid, out-of-order or nonopaque captured frame: pts={}/{} requested={} published={} sample={} held={} format={:?} first_nonopaque={:?}",
                        frame.frame.pts, self.frames,
                        frame.observation.requested_time, frame.observation.published_time,
                        frame.frame.source_sample.authored_time(), frame.frame.held, frame.format,
                        encoded_rgba.as_chunks::<4>().0.iter().find(|pixel| pixel[3] != 255),
                    ),
                ));
            }
            self.encoder
                .as_mut()
                .ok_or_else(|| io::Error::other("encoder already finished"))?
                .enqueue(encoded_rgba)?;
            if let Some(manifest) = self.manifest.as_mut() {
                writeln!(
                    manifest,
                    "{}\t{}\t{:.17}\t{:.17}\t{}",
                    frame.frame.pts,
                    frame.frame.source_sample.index(),
                    frame.observation.requested_time,
                    frame.observation.published_time,
                    frame.frame.held
                )?;
            }
            self.frames = self
                .frames
                .checked_add(1)
                .ok_or_else(|| io::Error::other("output frame overflow"))?;
            Ok(())
        })();
        if result.is_err() {
            self.failed = true;
            self.encoder.take();
        }
        result
    }

    #[cfg(test)]
    fn finish(self, expected_frames: u64) -> io::Result<(PathBuf, OutputFormat, String)> {
        self.finish_with_source_end(expected_frames, None)
    }

    fn finish_with_source_end(
        self,
        expected_frames: u64,
        source_end: Option<f64>,
    ) -> io::Result<(PathBuf, OutputFormat, String)> {
        self.finish_with_source_end_and_interrupt(expected_frames, source_end, &mut || Ok(()))
    }

    fn finish_with_source_end_and_interrupt(
        mut self,
        expected_frames: u64,
        source_end: Option<f64>,
        interrupt: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<(PathBuf, OutputFormat, String)> {
        if self.failed || self.frames == 0 || self.frames != expected_frames {
            return Err(io::Error::other(
                "sampling and encoder frame counts disagree",
            ));
        }
        let diagnostics = self
            .encoder
            .take()
            .ok_or_else(|| io::Error::other("encoder is inactive"))?
            .finish()?;
        interrupt()?;
        check_publication_cancellation(&self.cancellation)?;
        if self.options.format == OutputFormat::Mp4
            && (self.audio_frames.is_some() || source_end.is_some())
        {
            let staged = self
                .destination
                .as_ref()
                .ok_or_else(|| io::Error::other("output destination is missing"))?
                .work
                .join("video.mp4");
            if let Some(pcm_frames) = self.audio_frames {
                terminal_duration::finish_mp4_soundtrack(
                    &staged,
                    self.rate,
                    self.frames,
                    source_end,
                    pcm_frames,
                )?;
            } else if let Some(end) = source_end {
                terminal_duration::finish_mp4_source_end(&staged, self.rate, self.frames, end)?;
            }
        }
        check_publication_cancellation(&self.cancellation)?;
        if let Some(mut manifest) = self.manifest.take() {
            writeln!(manifest, "# complete frames={}", self.frames)?;
            manifest.flush()?;
            manifest.get_ref().sync_all()?;
        }
        let path = self
            .destination
            .take()
            .ok_or_else(|| io::Error::other("output already published"))?
            .publish(self.frames, || {
                interrupt()?;
                check_publication_cancellation(&self.cancellation)
            })?;
        Ok((path, self.options.format, diagnostics))
    }
}

fn check_publication_cancellation(cancellation: &CaptureCancellation) -> io::Result<()> {
    if cancellation.is_cancelled() {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "export cancelled before publication",
        ))
    } else {
        Ok(())
    }
}

fn encoder_command(
    options: &OutputOptions,
    rate: FrameRate,
    width: u32,
    height: u32,
    directory: &std::path::Path,
    soundtrack: bool,
) -> Command {
    let mut command = Command::new(&options.ffmpeg);
    command
        .current_dir(directory)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-nostats",
            "-y",
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgba",
            "-video_size",
        ])
        .arg(format!("{width}x{height}"))
        .arg("-framerate")
        .arg(format!("{}/{}", rate.numerator(), rate.denominator()))
        .args(["-i", "pipe:0"]);
    if soundtrack {
        command
            .args(["-f", "f32le", "-ar"])
            .arg(audio::SAMPLE_RATE.to_string())
            .args([
                "-ac",
                "2",
                "-i",
                audio::PCM_FILENAME,
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
            ])
            .args([
                "-c:a", "aac", "-b:a", "192k", "-ar:a", "48000", "-ac:a", "2",
            ]);
    } else {
        command.arg("-an");
    }
    command.args(["-sn", "-dn", "-fps_mode:v", "passthrough"]);
    match options.format {
        OutputFormat::Mp4 => {
            command.args(["-vf", "scale=in_range=full:out_range=limited:out_color_matrix=bt709,format=yuv420p,setparams=range=limited:color_primaries=bt709:color_trc=iec61966-2-1:colorspace=bt709",
                "-c:v", "libx264", "-preset", "veryfast", "-crf"])
                .arg(options.crf.to_string()).args(["-bf", "0", "-enc_time_base:v"])
                .arg(format!("{}:{}", rate.denominator(), rate.numerator()))
                .arg("-video_track_timescale").arg(rate.numerator().to_string())
                .args(["-movflags", "+faststart", "-f", "mp4", "video.mp4"]);
        }
        OutputFormat::PngSequence => {
            command.args([
                "-c:v",
                "png",
                "-pix_fmt",
                "rgba",
                "-threads",
                "1",
                "-start_number",
                "0",
                "-f",
                "image2",
                "frame-%010d.png",
            ]);
        }
    }
    command
}

#[derive(Debug)]
pub enum FileExportError<C> {
    Capture(CaptureRunError<C, io::Error>),
    Output(io::Error),
}
impl<C: fmt::Display> fmt::Display for FileExportError<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capture(e) => e.fmt(f),
            Self::Output(e) => write!(f, "file export: {e}"),
        }
    }
}
impl<C: Error + 'static> Error for FileExportError<C> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Capture(e) => Some(e),
            Self::Output(e) => Some(e),
        }
    }
}

#[cfg(test)]
mod tests;
