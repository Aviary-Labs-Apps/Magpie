//! `iced` wgpu shader viewport widget for planar YUV video frames.
//!
//! The widget uploads planar `YUV420P` / `Nv12` `DecodedVideoFrame`
//! textures to the GPU and renders them with `shaders/yuv.wgsl` via
//! `iced::widget::shader`. Plane data is only re-uploaded when
//! `frame_id` changes; textures are only recreated when the frame
//! dimensions (or pixel format) change.

use std::sync::Arc;

use iced::mouse;
use iced::wgpu;
use iced::widget::shader;
use iced::widget::shader::Viewport;
use iced::{Element, Fill, Rectangle};

use super::math::{
    COPY_BYTES_PER_ROW_ALIGNMENT, ColorMatrix, ShaderUniforms, VideoRect, YUV_SHADER_WGSL,
    compute_aspect_fit_rect, pack_rows_padded, rgb_u32_to_linear_rgba,
};
use crate::video_decoder::{DecodedVideoFrame, PixelFormat};

/// Pixel format of the uploaded plane textures (R8Unorm).
const PLANE_TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

// ---------------------------------------------------------------------------
// Frame state
// ---------------------------------------------------------------------------

/// State handle for the video viewport widget.
#[derive(Debug, Clone)]
pub struct VideoFrameState {
    pub frame: Option<Arc<DecodedVideoFrame>>,
    pub frame_id: u64,
    pub background_rgb: u32,
    pub corner_radius_px: f32,
    pub color_matrix: ColorMatrix,
    pub limited_range: bool,
}

impl Default for VideoFrameState {
    fn default() -> Self {
        Self {
            frame: None,
            frame_id: 0,
            background_rgb: 0x140C09,
            corner_radius_px: 0.0,
            color_matrix: ColorMatrix::Bt709,
            limited_range: true,
        }
    }
}

impl VideoFrameState {
    /// Returns the pixel format of the active frame, defaulting to
    /// `Yuv420p` when no frame is attached.
    pub fn pixel_format(&self) -> PixelFormat {
        match &self.frame {
            Some(frame) => frame.format,
            None => PixelFormat::Yuv420p,
        }
    }

    /// Returns the shader uniform code for the pixel format
    /// (`0 = Yuv420p`, `1 = Nv12`).
    pub fn format_code(&self) -> u32 {
        if self.pixel_format() == PixelFormat::Nv12 {
            1
        } else {
            0
        }
    }

    /// Returns the shader uniform code for the color range
    /// (`0 = Limited`, `1 = Full`).
    pub fn color_range_code(&self) -> u32 {
        if self.limited_range { 0 } else { 1 }
    }

    /// Returns the shader uniform code for the color matrix
    /// (`0 = BT.709`, `1 = BT.601`).
    pub fn color_matrix_code(&self) -> u32 {
        if self.color_matrix == ColorMatrix::Bt601 {
            1
        } else {
            0
        }
    }
}

// ---------------------------------------------------------------------------
// Texture set identity (cache invalidation)
// ---------------------------------------------------------------------------

/// Identity of the cached GPU texture set.
///
/// The pipeline recreates the plane textures only when
/// `(width, height, format)` changes; plane data is uploaded only when
/// `frame_id` changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureSetIdentity {
    pub width: u32,
    pub height: u32,
    pub format: wgpu::TextureFormat,
    pub last_frame_id: u64,
}

impl TextureSetIdentity {
    /// Returns `true` when the plane textures must be recreated because
    /// the requested `(width, height, format)` differs from the cached
    /// dimensions.
    pub fn needs_texture_recreate(
        &self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> bool {
        self.width != width || self.height != height || self.format != format
    }

    /// Returns `true` when plane data must be uploaded because
    /// `frame_id` differs from the cached frame id.
    pub fn needs_upload(&self, frame_id: u64) -> bool {
        self.last_frame_id != frame_id
    }
}

impl Default for TextureSetIdentity {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            format: wgpu::TextureFormat::R8Unorm,
            last_frame_id: 0,
        }
    }
}

// ---------------------------------------------------------------------------
// Plane layout helpers
// ---------------------------------------------------------------------------

/// A video plane role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plane {
    Y,
    U,
    V,
}

/// Computes the texel dimensions and row byte count for a plane.
///
/// Returns `None` for planes that do not exist for the given pixel
/// format (the `V` plane of `Nv12`).
fn plane_info(frame: &DecodedVideoFrame, plane: Plane) -> Option<(u32, usize, usize)> {
    match frame.format {
        PixelFormat::Yuv420p => match plane {
            Plane::Y => Some((frame.width, frame.height as usize, frame.width as usize)),
            Plane::U | Plane::V => {
                let width = frame.width / 2;
                let height = frame.height / 2;
                Some((width, height as usize, width as usize))
            }
        },
        PixelFormat::Nv12 => match plane {
            Plane::Y => Some((frame.width, frame.height as usize, frame.width as usize)),
            // Nv12 interleaves U and V samples in the U plane.
            Plane::U => Some((frame.width, frame.height as usize, frame.width as usize * 2)),
            Plane::V => None,
        },
    }
}

// ---------------------------------------------------------------------------
// Shader uniform construction
// ---------------------------------------------------------------------------

/// Builds the `ShaderUniforms` block for the current state, quad rect,
/// and viewport size.
fn build_uniforms(
    state: &VideoFrameState,
    rect: &VideoRect,
    viewport_size: [f32; 2],
    convert_srgb_to_linear: u32,
) -> ShaderUniforms {
    let bg_color = rgb_u32_to_linear_rgba(state.background_rgb);
    ShaderUniforms {
        format: state.format_code(),
        color_range: state.color_range_code(),
        color_matrix: state.color_matrix_code(),
        corner_radius_px: state.corner_radius_px,
        rect_origin_px: [rect.x, rect.y],
        rect_size_px: [rect.width, rect.height],
        viewport_size_px: viewport_size,
        uv_scale: [1.0, 1.0],
        bg_color,
        convert_srgb_to_linear,
        _pad: [0, 0, 0],
    }
}

// ---------------------------------------------------------------------------
// YuvPipeline
// ---------------------------------------------------------------------------

/// The wgpu pipeline that owns the YUV shader, bind group, and plane
/// textures.
pub struct YuvPipeline {
    device: wgpu::Device,
    queue: wgpu::Queue,
    render_format_is_srgb: bool,
    sampler: wgpu::Sampler,
    bind_group_layout: wgpu::BindGroupLayout,
    render_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    dummy_texture: wgpu::Texture,
    dummy_view: wgpu::TextureView,
    y_view: Option<wgpu::TextureView>,
    u_view: Option<wgpu::TextureView>,
    v_view: Option<wgpu::TextureView>,
    y_texture: Option<wgpu::Texture>,
    u_texture: Option<wgpu::Texture>,
    v_texture: Option<wgpu::Texture>,
    bind_group: wgpu::BindGroup,
    texture_identity: TextureSetIdentity,
}

impl YuvPipeline {
    /// Creates the pipeline state from a device, queue, and the
    /// render target format.
    fn create(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        // Shader module for the YUV shaders.
        let shader_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("magpie yuv shader module"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(YUV_SHADER_WGSL)),
        });

        // Bind group layout: uniform params, y/u/v textures, sampler.
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("magpie yuv bind group layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        // Pipeline layout.
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("magpie yuv pipeline layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        // Render pipeline.
        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("magpie yuv render pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: 1,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader_module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::SrcAlpha,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Src,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Max,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::all(),
                })],
            }),
            multiview: None,
            cache: None,
        });

        // Uniform buffer for the ShaderUniforms block.
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("magpie yuv uniforms"),
            size: std::mem::size_of::<ShaderUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // 1x1 dummy R8Unorm texture for the unused V slot of Nv12.
        let dummy_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("magpie yuv dummy texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        // Sampler with Linear filtering and ClampToEdge addressing.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("magpie yuv sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            lod_min_clamp: 0.0,
            lod_max_clamp: f32::MAX,
            compare: None,
            anisotropy_clamp: 1,
            border_color: None,
        });

        // Views for the (initially dummy) plane slots.
        let dummy_view = dummy_texture.create_view(&wgpu::TextureViewDescriptor {
            label: None,
            format: None,
            dimension: None,
            usage: None,
            aspect: wgpu::TextureAspect::All,
            base_mip_level: 0,
            mip_level_count: None,
            base_array_layer: 0,
            array_layer_count: None,
        });

        // Initial bind group with the dummy texture for the V slot.
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("magpie yuv bind group"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &uniform_buffer,
                        offset: 0,
                        size: None,
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&dummy_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&dummy_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&dummy_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        Self {
            device: device.clone(),
            queue: queue.clone(),
            render_format_is_srgb: format.is_srgb(),
            sampler,
            bind_group_layout,
            render_pipeline,
            uniform_buffer,
            dummy_texture,
            dummy_view,
            y_view: None,
            u_view: None,
            v_view: None,
            y_texture: None,
            u_texture: None,
            v_texture: None,
            bind_group,
            texture_identity: TextureSetIdentity::default(),
        }
    }
}

impl shader::Pipeline for YuvPipeline {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        Self::create(device, queue, format)
    }

    fn trim(&mut self) {}
}

impl YuvPipeline {
    /// Updates the pipeline state from a frame state and the viewport.
    fn update(&mut self, state: &VideoFrameState, viewport: &Viewport) {
        // Frame dimensions (zero when no frame is attached).
        let (frame_w, frame_h) = match &state.frame {
            Some(frame) if frame.is_valid_dimensions() => (frame.width, frame.height),
            _ => (0, 0),
        };

        // Recreate the plane textures only when (width, height, format) changes.
        if self
            .texture_identity
            .needs_texture_recreate(frame_w, frame_h, PLANE_TEXTURE_FORMAT)
        {
            self.recreate_plane_textures(state);
        }

        // Upload plane data only when frame_id changed.
        if self.texture_identity.needs_upload(state.frame_id)
            && let Some(frame) = &state.frame
        {
            self.upload_plane_data(frame);
        }

        // Quad rect from the viewport bounds and frame dimensions.
        let bounds_w = viewport.physical_width() as f32;
        let bounds_h = viewport.physical_height() as f32;
        let rect = compute_aspect_fit_rect(bounds_w, bounds_h, frame_w, frame_h);
        let convert_srgb_to_linear = u32::from(self.render_format_is_srgb);
        let uniforms = build_uniforms(state, &rect, [bounds_w, bounds_h], convert_srgb_to_linear);
        self.queue
            .write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

        // Cache the identity for the next frame.
        self.texture_identity = TextureSetIdentity {
            width: frame_w,
            height: frame_h,
            format: PLANE_TEXTURE_FORMAT,
            last_frame_id: state.frame_id,
        };
        self.rebuild_bind_group();
    }

    /// Recreates the plane textures when the frame dimensions change.
    fn recreate_plane_textures(&mut self, state: &VideoFrameState) {
        let (frame_w, frame_h) = match &state.frame {
            Some(frame) if frame.is_valid_dimensions() => (frame.width, frame.height),
            _ => return,
        };

        // Y plane (full frame size).
        let y = self.create_plane_texture(frame_w, frame_h);
        self.y_texture = Some(y.clone());
        self.y_view = Some(self.view_of(&y));

        // U plane: half resolution for Yuv420p; for Nv12 the U samples
        // are interleaved with V in the U plane data.
        match state.pixel_format() {
            PixelFormat::Yuv420p => {
                let (w, h) = (frame_w / 2, frame_h / 2);
                let u = self.create_plane_texture(w, h);
                self.u_texture = Some(u.clone());
                self.u_view = Some(self.view_of(&u));
                // V plane: half resolution, only for Yuv420p.
                let v = self.create_plane_texture(w, h);
                self.v_texture = Some(v.clone());
                self.v_view = Some(self.view_of(&v));
            }
            PixelFormat::Nv12 => {
                // U/V interleaved in u_plane; the V slot reuses the
                // dummy texture.
                let u = self.create_plane_texture(frame_w, frame_h);
                self.u_texture = Some(u.clone());
                self.u_view = Some(self.view_of(&u));
                self.v_texture = None;
                // The V slot reuses the dummy 1x1 texture.
                self.v_view = Some(self.view_of(&self.dummy_texture));
            }
        }
    }

    /// Creates a 1-byte-per-texel R8Unorm plane texture.
    fn create_plane_texture(&self, width: u32, height: u32) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("magpie yuv plane texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: PLANE_TEXTURE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    /// Creates a texture view for a plane texture.
    fn view_of(&self, texture: &wgpu::Texture) -> wgpu::TextureView {
        texture.create_view(&wgpu::TextureViewDescriptor {
            label: None,
            format: None,
            dimension: None,
            usage: None,
            aspect: wgpu::TextureAspect::All,
            base_mip_level: 0,
            mip_level_count: None,
            base_array_layer: 0,
            array_layer_count: None,
        })
    }

    /// Uploads the plane data of a frame (called only when `frame_id`
    /// changed).
    fn upload_plane_data(&mut self, frame: &DecodedVideoFrame) {
        for plane in [Plane::Y, Plane::U, Plane::V] {
            let Some((w, h, row_bytes)) = plane_info(frame, plane) else {
                continue;
            };
            let Some(texture) = self.texture_for_plane(plane) else {
                continue;
            };
            let Some((src, src_stride)) = Self::plane_src(frame, plane) else {
                continue;
            };
            // Pack the rows, aligning each row to the wgpu copy alignment.
            let data =
                pack_rows_padded(src, row_bytes, src_stride, h, COPY_BYTES_PER_ROW_ALIGNMENT);
            // Each row is padded to a multiple of COPY_BYTES_PER_ROW_ALIGNMENT.
            let texture_info = wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            };
            self.queue.write_texture(
                texture_info,
                &data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row_len(row_bytes) as u32),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: w,
                    height: h as u32,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Returns the texture handle for a plane, if it was created.
    fn texture_for_plane(&self, plane: Plane) -> Option<&wgpu::Texture> {
        match plane {
            Plane::Y => self.y_texture.as_ref(),
            Plane::U => self.u_texture.as_ref(),
            Plane::V => self.v_texture.as_ref(),
        }
    }

    /// Returns the source plane bytes and the source row stride.
    fn plane_src(frame: &DecodedVideoFrame, plane: Plane) -> Option<(&[u8], usize)> {
        match plane {
            Plane::Y => Some((&frame.y_plane, frame.y_stride)),
            Plane::U => Some((&frame.u_plane, frame.u_stride)),
            Plane::V => Some((&frame.v_plane, frame.v_stride)),
        }
    }

    /// Rebuilds the bind group from the current texture views.
    fn rebuild_bind_group(&mut self) {
        let y = self.y_view.as_ref().unwrap_or(&self.dummy_view);
        let u = self.u_view.as_ref().unwrap_or(&self.dummy_view);
        let v = self.v_view.as_ref().unwrap_or(&self.dummy_view);
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("magpie yuv bind group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.uniform_buffer,
                        offset: 0,
                        size: None,
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(y),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(u),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(v),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        self.bind_group = bind_group;
    }

    /// Renders the quad via the render pipeline.
    fn render(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        _clip_bounds: &Rectangle<u32>,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("magpie yuv pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.render_pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..4, 0..1);
    }
}

/// Returns the row stride used when uploading plane data: each row is
/// padded to a multiple of `COPY_BYTES_PER_ROW_ALIGNMENT`.
fn padded_row_len(row_bytes: usize) -> usize {
    row_bytes.div_ceil(COPY_BYTES_PER_ROW_ALIGNMENT) * COPY_BYTES_PER_ROW_ALIGNMENT
}

// ---------------------------------------------------------------------------
// VideoPrimitive and the program
// ---------------------------------------------------------------------------

/// The shader primitive produced by the viewport program.
#[derive(Debug)]
pub struct VideoPrimitive {
    state: VideoFrameState,
}

impl VideoPrimitive {
    fn new(state: &VideoFrameState) -> Self {
        Self {
            state: state.clone(),
        }
    }
}

impl shader::Primitive for VideoPrimitive {
    type Pipeline = YuvPipeline;

    fn prepare(
        &self,
        pipeline: &mut YuvPipeline,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        pipeline.update(&self.state, viewport);
    }

    fn render(
        &self,
        pipeline: &YuvPipeline,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clip_bounds: &Rectangle<u32>,
    ) {
        pipeline.render(encoder, target, clip_bounds);
    }
}

/// The program state and logic for the video viewport widget.
pub struct VideoViewportProgram {
    state: VideoFrameState,
}

impl<Message> shader::Program<Message> for VideoViewportProgram {
    type State = VideoFrameState;
    type Primitive = VideoPrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        VideoPrimitive::new(&self.state)
    }
}

/// Creates a shader element that renders the video frame carried by
/// `state`, filling the available space.
pub fn video_viewport<'a, Message: 'a>(state: VideoFrameState) -> Element<'a, Message> {
    let shader = shader::Shader::new(VideoViewportProgram { state });
    shader.width(Fill).height(Fill).into()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_frame_state_default_matches_spec() {
        let state = VideoFrameState::default();
        assert!(state.frame.is_none());
        assert_eq!(state.frame_id, 0);
        assert_eq!(state.background_rgb, 0x140C09);
        assert_eq!(state.corner_radius_px, 0.0);
        assert!(matches!(state.color_matrix, ColorMatrix::Bt709));
        assert!(state.limited_range);
    }

    #[test]
    fn texture_set_identity_same_frame_needs_no_recreate_or_upload() {
        let identity = TextureSetIdentity {
            width: 1920,
            height: 1080,
            format: wgpu::TextureFormat::R8Unorm,
            last_frame_id: 7,
        };
        assert!(!identity.needs_texture_recreate(1920, 1080, wgpu::TextureFormat::R8Unorm));
        assert!(!identity.needs_upload(7));
    }

    #[test]
    fn texture_set_identity_changed_frame_id_uploads_only() {
        let identity = TextureSetIdentity {
            width: 1920,
            height: 1080,
            format: wgpu::TextureFormat::R8Unorm,
            last_frame_id: 7,
        };
        assert!(!identity.needs_texture_recreate(1920, 1080, wgpu::TextureFormat::R8Unorm));
        assert!(identity.needs_upload(8));
    }

    #[test]
    fn texture_set_identity_dimension_swap_recreates() {
        // Auto-rotation swap: 1080x2400 becomes 2400x1080.
        let identity = TextureSetIdentity {
            width: 1080,
            height: 2400,
            format: wgpu::TextureFormat::R8Unorm,
            last_frame_id: 1,
        };
        assert!(identity.needs_texture_recreate(2400, 1080, wgpu::TextureFormat::R8Unorm));
        assert!(identity.needs_upload(2));
    }

    #[test]
    fn video_viewport_smoke_test() {
        let element = video_viewport::<()>(VideoFrameState::default());
        let _ = element;
    }
}
