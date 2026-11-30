//! Uniform exposure of the already-composited opaque SDR renderer output.

use std::{io, sync::OnceLock};

use noon::integration::FrameRate;

/// Sample a shutter that opens at the output timestamp. An angle of 180°
/// exposes half of a frame period. The source and output range clip exposure
/// at their endpoints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionBlur {
    shutter_angle: f64,
    samples: u8,
}

impl MotionBlur {
    pub fn new(shutter_angle: f64, samples: u8) -> io::Result<Self> {
        if !(shutter_angle > 0.0 && shutter_angle <= 360.0) || !(2..=32).contains(&samples) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "motion blur needs a shutter angle in (0, 360] and 2 to 32 samples",
            ));
        }
        Ok(Self {
            shutter_angle,
            samples,
        })
    }

    pub(super) fn sample_times(
        self,
        start: f64,
        end: f64,
        rate: FrameRate,
    ) -> impl Iterator<Item = f64> {
        let frame_seconds = f64::from(rate.denominator()) / f64::from(rate.numerator());
        let exposure = (frame_seconds * (self.shutter_angle / 360.0)).min(end - start);
        (1..self.samples)
            .map(move |i| (start + exposure * (f64::from(i) / f64::from(self.samples))).min(end))
    }
}

pub(super) struct Exposure {
    sum: Vec<[u32; 3]>,
    rgba: Vec<u8>,
}

impl Exposure {
    pub(super) fn new(rgba: &[u8]) -> io::Result<Self> {
        let mut sum = Vec::new();
        sum.try_reserve_exact(rgba.len() / 4)
            .map_err(io::Error::other)?;
        sum.resize(rgba.len() / 4, [0; 3]);
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(rgba.len())
            .map_err(io::Error::other)?;
        pixels.resize(rgba.len(), 255);
        Ok(Self { sum, rgba: pixels })
    }

    pub(super) fn add(&mut self, rgba: &[u8]) {
        static TO_LINEAR: OnceLock<[u32; 256]> = OnceLock::new();
        let decode = TO_LINEAR.get_or_init(|| {
            std::array::from_fn(|i| {
                let value = i as f64 / 255.0;
                let linear = if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                };
                (linear * 65535.0).round() as u32
            })
        });
        for (sum, pixel) in self.sum.iter_mut().zip(rgba.as_chunks::<4>().0) {
            for i in 0..3 {
                sum[i] += decode[usize::from(pixel[i])];
            }
        }
    }

    pub(super) fn finish(&mut self, blur: MotionBlur) -> &[u8] {
        static TO_SRGB: OnceLock<Vec<u8>> = OnceLock::new();
        let encode = TO_SRGB.get_or_init(|| {
            (0..=65535)
                .map(|i| {
                    let linear = f64::from(i) / 65535.0;
                    let value = if linear <= 0.0031308 {
                        linear * 12.92
                    } else {
                        1.055 * linear.powf(1.0 / 2.4) - 0.055
                    };
                    (value * 255.0).round() as u8
                })
                .collect()
        });
        let samples = u32::from(blur.samples);
        for (sum, pixel) in self.sum.iter_mut().zip(self.rgba.as_chunks_mut::<4>().0) {
            for i in 0..3 {
                pixel[i] = encode[((sum[i] + samples / 2) / samples) as usize];
            }
            *sum = [0; 3];
        }
        &self.rgba
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_a_bounded_fraction_of_the_exact_frame_period() {
        assert!(MotionBlur::new(f64::NAN, 8).is_err());
        assert!(MotionBlur::new(361.0, 8).is_err());
        assert!(MotionBlur::new(120.0, 33).is_err());
        assert!(MotionBlur::new(120.0, 1).is_err());

        let blur = MotionBlur::new(180.0, 4).unwrap();
        let rate = FrameRate::new(30_000, 1001).unwrap();
        let times: Vec<_> = blur.sample_times(1.0, 2.0, rate).collect();
        let period = 1001.0 / 30_000.0;
        assert_eq!(
            times,
            [
                1.0 + period / 8.0,
                1.0 + period / 4.0,
                1.0 + 3.0 * period / 8.0
            ]
        );
        let end = 1.001;
        let times: Vec<_> = blur.sample_times(1.0, end, rate).collect();
        assert_eq!(times[2], 1.0 + (end - 1.0) * 0.75);
    }

    #[test]
    fn exposure_averages_in_linear_light_and_reuses_cleared_storage() {
        let blur = MotionBlur::new(180.0, 2).unwrap();
        let black = [0, 0, 0, 255];
        let white = [255; 4];
        let mut exposure = Exposure::new(&black).unwrap();
        exposure.add(&black);
        exposure.add(&white);
        assert_eq!(exposure.finish(blur), [188, 188, 188, 255]);
        let color = [1, 72, 233, 255];
        exposure.add(&color);
        exposure.add(&color);
        assert_eq!(exposure.finish(blur), color);
    }
}
