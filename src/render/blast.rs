//! What drawing a fire and drawing a shockwave share: each one's way out as a
//! texture, and what a march needs to know of the camera.

use super::*;
use crate::spread::Way;

/// Each blast's way out on the GPU, for as long as there's the blast.
#[derive(Default)]
pub(super) struct Ways(HashMap<Entity, TextureView>);

impl Ways {
    /// Uploads those that are new, and drops those that are gone.
    pub fn keep<'a>(
        &mut self,
        device: &RenderDevice,
        queue: &RenderQueue,
        blasts: impl Iterator<Item = (Entity, &'a Way)> + Clone,
    ) {
        self.0.retain(|id, _| blasts.clone().any(|(other, _)| other == *id));
        for (id, way) in blasts {
            self.0.entry(id).or_insert_with(|| upload(device, queue, way));
        }
    }

    pub fn get(&self, id: Entity) -> Option<&TextureView> {
        self.0.get(&id)
    }
}

fn upload(device: &RenderDevice, queue: &RenderQueue, way: &Way) -> TextureView {
    let texture = device.create_texture_with_data(
        queue,
        &TextureDescriptor {
            label: Some("smoke_way"),
            size: Extent3d {
                width: way.dims.x,
                height: way.dims.y,
                depth_or_array_layers: way.dims.z,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D3,
            format: if way.keeps_corners {
                TextureFormat::Rgba16Float
            } else {
                TextureFormat::R16Float
            },
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        },
        TextureDataOrder::LayerMajor,
        bytemuck::cast_slice(&way.texels),
    );
    texture.create_view(&TextureViewDescriptor::default())
}

/// What the shaders that read the scene's depth are compiled with.
pub(super) fn multisampled(msaa: bool) -> Vec<ShaderDefVal> {
    if msaa { vec!["MULTISAMPLED".into()] } else { Vec::new() }
}

/// A camera, as the marches see it: in the internal frame (metres, Y up).
pub(super) struct Eye {
    viewport: UVec4,
    /// The viewport's size in pixels.
    pub size: UVec2,
    pub place: Vec3,
    near: f32,
    /// To the right and up on the screen.
    pub right: Vec3,
    pub up: Vec3,
    /// How many screen heights something one metre high and one metre away
    /// covers, twice.
    pub zoom: f32,
    exposure: f32,
    clip_from_internal: Mat4,
    internal_from_clip: Mat4,
}

impl Eye {
    /// `None` for an orthographic camera: the marches need a perspective one,
    /// as the smoke's do.
    pub fn new(view: &ExtractedView, camera: &ExtractedCamera, frame: &SmokeFrame) -> Option<Self> {
        if view.clip_from_view.w_axis.w == 1.0 {
            return None;
        }
        let world_from_view = view.world_from_view.to_matrix();
        let clip_from_world = view
            .clip_from_world
            .unwrap_or_else(|| view.clip_from_view * world_from_view.inverse());
        let internal_from_world = frame.internal_from_world;
        let internal_from_view = internal_from_world * world_from_view;
        Some(Self {
            viewport: view.viewport,
            size: view.viewport.zw().max(UVec2::ONE),
            place: internal_from_view.w_axis.truncate(),
            near: view.clip_from_view.w_axis.z * internal_from_world.x_axis.truncate().length(),
            right: internal_from_view.x_axis.truncate().normalize_or_zero(),
            up: internal_from_view.y_axis.truncate().normalize_or_zero(),
            zoom: view.clip_from_view.y_axis.y,
            exposure: camera.exposure,
            clip_from_internal: clip_from_world * internal_from_world.inverse(),
            internal_from_clip: internal_from_view * view.clip_from_view.inverse(),
        })
    }

    /// The part of the viewport a box may cover, in pixels, or `None`.
    pub fn sees(&self, bounds: (Vec3, Vec3)) -> Option<(UVec2, UVec2)> {
        screen_rect(
            self.clip_from_internal,
            self.place,
            self.near,
            self.size.as_vec2(),
            [bounds],
        )
        .map(|(lo, hi)| (lo.as_uvec2(), hi.as_uvec2()))
    }

    /// The viewport's size at 1 over `divisor` of its resolution.
    pub fn low(&self, divisor: f32) -> UVec2 {
        (self.size.as_vec2() / divisor).ceil().as_uvec2().max(UVec2::ONE)
    }

    /// A rectangle of the viewport, at 1 over `divisor` of its resolution,
    /// with a pixel to spare all round: min.xy, max.xy (exclusive).
    pub fn low_rect(&self, (lo, hi): (UVec2, UVec2), divisor: f32) -> UVec4 {
        let from = (lo.as_vec2() / divisor).floor().as_uvec2().saturating_sub(UVec2::ONE);
        let to = ((hi.as_vec2() / divisor).ceil().as_uvec2() + UVec2::ONE).min(self.low(divisor));
        UVec4::new(from.x, from.y, to.x, to.y)
    }

    /// Where a rectangle of the viewport is in the render target.
    pub fn scissor(&self, (lo, hi): (UVec2, UVec2)) -> UVec4 {
        let size = (hi - lo).max(UVec2::ONE);
        UVec4::new(self.viewport.x + lo.x, self.viewport.y + lo.y, size.x, size.y)
    }

    /// The camera for a march at 1 over `divisor` of the resolution, with
    /// nothing else filled in.
    pub fn uniform(&self, divisor: f32) -> GpuView {
        let (size, low) = (self.size.as_vec2(), self.low(divisor).as_vec2());
        GpuView {
            world_from_clip: self.internal_from_clip,
            camera_position: self.place.extend(self.near),
            target_size: Vec4::new(size.x, size.y, low.x, low.y),
            viewport: Vec4::new(self.viewport.x as f32, self.viewport.y as f32, 0.0, 0.0),
            march: Vec4::new(self.exposure, 0.0, 0.0, divisor),
            rect: UVec4::ZERO,
            params: UVec4::ZERO,
            facet: UVec4::new(1, 1, 0, 0),
            facet_f: Vec4::ZERO,
            facet_rect: UVec4::ZERO,
            facet_px: UVec4::ZERO,
        }
    }
}
