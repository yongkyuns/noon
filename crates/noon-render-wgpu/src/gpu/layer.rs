//! Blend and depth operations used to isolate a fragment's visible contribution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Layer {
    #[default]
    Paint,
    Depth,
    Earlier,
    Later,
    Background,
    Capture,
}

pub(super) type LayerPipelines =
    [[std::sync::OnceLock<wgpu::RenderPipeline>; Layer::Capture as usize]; 2];

impl Layer {
    pub(super) fn target(
        self,
        format: wgpu::TextureFormat,
        blend: Option<wgpu::BlendState>,
    ) -> wgpu::ColorTargetState {
        let attenuation = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        wgpu::ColorTargetState {
            format,
            blend: match self {
                Self::Paint | Self::Depth => blend,
                Self::Capture => None,
                // Output alpha is independent of depth order. Composite it once
                // on the destination to retain exact opaque capture alpha.
                Self::Background => Some(wgpu::BlendState {
                    color: attenuation,
                    alpha: wgpu::BlendComponent::OVER,
                }),
                Self::Earlier | Self::Later => Some(wgpu::BlendState {
                    color: attenuation,
                    alpha: attenuation,
                }),
            },
            write_mask: if self == Self::Depth {
                wgpu::ColorWrites::empty()
            } else {
                wgpu::ColorWrites::ALL
            },
        }
    }
    pub(super) fn targets(
        self,
        format: wgpu::TextureFormat,
        blend: Option<wgpu::BlendState>,
    ) -> [Option<wgpu::ColorTargetState>; 2] {
        [
            Some(self.target(format, blend)),
            (self == Layer::Capture).then_some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::R32Uint,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
        ]
    }
    pub(super) fn entry(self, original: &str) -> std::borrow::Cow<'_, str> {
        if self == Layer::Capture {
            format!(
                "capture_{}",
                original.strip_prefix("fs_").expect("fragment entry")
            )
            .into()
        } else {
            original.into()
        }
    }
    pub(super) fn depth(
        self,
        write: bool,
        compare: wgpu::CompareFunction,
    ) -> (bool, wgpu::CompareFunction) {
        match self {
            Self::Paint => (write, compare),
            Self::Background | Self::Capture => (false, compare),
            Self::Depth => (true, wgpu::CompareFunction::Always),
            Self::Earlier => (false, wgpu::CompareFunction::Less),
            Self::Later => (false, wgpu::CompareFunction::LessEqual),
        }
    }
}
