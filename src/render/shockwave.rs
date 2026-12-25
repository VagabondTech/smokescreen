//! Draws shockwaves ([`crate::shockwave`]). Per camera: how they bend the
//! light, worked out at a quarter of the resolution (`shock_march.wesl`), then
//! the whole picture read and written back bent (`shock_bend.wesl`), once,
//! after everything in the world is drawn and before the final touches. A
//! camera with none in view does neither.

use super::{
    blast::{Eye, Ways},
    *,
};
use crate::shockwave::WaveFrame;

/// The march's resolution: the shell is smooth.
const DIVISOR: f32 = 4.0;
/// How thick the shell is, as a share of how far it gets.
const THICK: f32 = 0.025;
/// How far it goes of its reach, so all of the shell stays within its grid.
const GOES: f32 = 0.97;

/// `shock_march.wesl`'s `Wave`. In the internal frame.
#[derive(ShaderType, Clone, Copy)]
struct GpuWave {
    grid_min: Vec4,
    grid_dims: Vec4,
    bounds_min: Vec4,
    bounds_max: Vec4,
    /// xyz: the camera's right, w: how strongly it bends.
    right: Vec4,
    /// xyz: the camera's up.
    up: Vec4,
}

#[derive(Resource)]
pub(super) struct WavePipelines {
    /// Without MSAA, and with it.
    layouts: [BindGroupLayoutDescriptor; 2],
    marches: [CachedRenderPipelineId; 2],
    bend_layouts: [BindGroupLayoutDescriptor; 2],
    bend_shader: Handle<Shader>,
}

#[derive(Resource, Default)]
pub(super) struct WaveWays(Ways);

#[derive(Resource, Default)]
pub(super) struct WaveUniforms {
    waves: DynamicUniformBuffer<GpuWave>,
    views: DynamicUniformBuffer<GpuView>,
}

/// The waves one camera sees.
#[derive(Component)]
pub(super) struct ViewWaves {
    /// How the near side of each wave bends the light, and the far side.
    sides: [CachedTexture; 2],
    msaa: bool,
    bend: CachedRenderPipelineId,
    view_offset: u32,
    /// Each one's way, uniform, and the part of the texture it may cover:
    /// min.xy, max.xy (exclusive).
    draws: Vec<(TextureView, u32, UVec4)>,
}

impl ViewWaves {
    /// How many waves the camera draws.
    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.draws.len()
    }
}

fn multisampled(msaa: bool) -> Vec<ShaderDefVal> {
    if msaa { vec!["MULTISAMPLED".into()] } else { Vec::new() }
}

/// One full-screen pipeline.
fn whole_picture(
    label: &'static str,
    layout: &BindGroupLayoutDescriptor,
    shader: &Handle<Shader>,
    defs: Vec<ShaderDefVal>,
    targets: Vec<Option<ColorTargetState>>,
) -> RenderPipelineDescriptor {
    RenderPipelineDescriptor {
        label: Some(label.into()),
        layout: vec![layout.clone()],
        vertex: VertexState {
            shader: shader.clone(),
            shader_defs: defs.clone(),
            entry_point: Some("vertex".into()),
            ..default()
        },
        fragment: Some(FragmentState {
            shader: shader.clone(),
            shader_defs: defs,
            entry_point: Some("fragment".into()),
            targets,
            ..default()
        }),
        ..default()
    }
}

/// The pipeline that bends a picture of a format, with MSAA or without, made
/// the first time such a camera draws, wave or no wave.
#[derive(Resource, Default)]
pub(super) struct Benders(HashMap<(TextureFormat, bool), CachedRenderPipelineId>);

pub(super) fn init_shockwaves(
    mut commands: Commands,
    adapter: Res<RenderAdapter>,
    device: Res<RenderDevice>,
    asset_server: Res<AssetServer>,
    pipeline_cache: Res<PipelineCache>,
) {
    if !compute_supported(adapter.get_downlevel_capabilities().flags, &device.limits()) {
        return;
    }
    let [shader, bend_shader] = shock_shaders(&asset_server);
    let depth = |msaa| {
        if msaa {
            texture_depth_2d_multisampled()
        } else {
            texture_depth_2d()
        }
    };
    let both = [false, true].map(|msaa| {
        let layout = BindGroupLayoutDescriptor::new(
            if msaa {
                "shock_march_layout_msaa"
            } else {
                "shock_march_layout"
            },
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    uniform_buffer::<GpuWave>(true),
                    uniform_buffer::<GpuView>(true),
                    depth(msaa),
                    texture_3d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                ),
            ),
        );
        let add = BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Add,
        };
        let march = pipeline_cache.queue_render_pipeline(whole_picture(
            "shock_march_pipeline",
            &layout,
            &shader,
            multisampled(msaa),
            vec![
                Some(ColorTargetState {
                    format: TextureFormat::Rgba16Float,
                    blend: Some(BlendState { color: add, alpha: add }),
                    write_mask: ColorWrites::ALL,
                });
                2
            ],
        ));
        (layout, march)
    });
    let [(plain, plain_march), (msaa, msaa_march)] = both;
    commands.insert_resource(WavePipelines {
        layouts: [plain, msaa],
        marches: [plain_march, msaa_march],
        bend_layouts: [false, true].map(|msaa| {
            BindGroupLayoutDescriptor::new(
                if msaa {
                    "shock_bend_layout_msaa"
                } else {
                    "shock_bend_layout"
                },
                &BindGroupLayoutEntries::sequential(
                    ShaderStages::FRAGMENT,
                    (
                        texture_2d(TextureSampleType::Float { filterable: true }),
                        texture_2d(TextureSampleType::Float { filterable: true }),
                        texture_2d(TextureSampleType::Float { filterable: true }),
                        sampler(SamplerBindingType::Filtering),
                        uniform_buffer::<GpuView>(true),
                        depth(msaa),
                    ),
                ),
            )
        }),
        bend_shader,
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_shockwaves(
    mut commands: Commands,
    views: Query<(Entity, &ExtractedView, &ExtractedCamera, &Msaa), With<SmokeCamera>>,
    waves: Res<WaveFrame>,
    frame: Res<SmokeFrame>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut texture_cache: ResMut<TextureCache>,
    mut ways: ResMut<WaveWays>,
    mut uniforms: ResMut<WaveUniforms>,
    mut benders: ResMut<Benders>,
    pipelines: Option<Res<WavePipelines>>,
    pipeline_cache: Res<PipelineCache>,
) {
    // Without compute shaders nothing draws them.
    let Some(pipelines) = pipelines else {
        return;
    };
    let each = waves.0.iter().map(|wave| (wave.id, &*wave.way));
    ways.0.keep(&device, &queue, each);
    uniforms.waves.clear();
    uniforms.views.clear();
    for (entity, view, camera, msaa) in &views {
        let msaa = msaa.samples() > 1;
        let bend = *benders.0.entry((view.target_format, msaa)).or_insert_with(|| {
            pipeline_cache.queue_render_pipeline(whole_picture(
                "shock_bend_pipeline",
                &pipelines.bend_layouts[msaa as usize],
                &pipelines.bend_shader,
                multisampled(msaa),
                vec![Some(view.target_format.into())],
            ))
        });
        let prepared = (|| {
            if waves.0.iter().all(|wave| wave.through < 0.0) {
                return None;
            }
            let eye = Eye::new(view, camera, &frame)?;
            let draws: Vec<_> = waves
                .0
                .iter()
                .filter(|wave| wave.through >= 0.0)
                .filter_map(|wave| {
                    let way = &wave.way;
                    let rect = eye.low_rect(eye.sees(way.bounds)?, DIVISOR);
                    // Fastest at first, then held back by the air it squeezes,
                    // much as a real one is.
                    let through = wave.through;
                    let got = GOES * through.powf(0.6);
                    // Weaker the more air it's spread over, and nothing at
                    // the end.
                    let strength = wave.strength * (1.0 - through).powf(0.8);
                    let offset = uniforms.waves.push(&GpuWave {
                        grid_min: way.min.extend(way.voxel_size),
                        grid_dims: way.dims.as_vec3().extend(way.reach),
                        bounds_min: way.bounds.0.extend(got),
                        bounds_max: way.bounds.1.extend(THICK),
                        right: eye.right.extend(strength),
                        up: eye.up.extend(0.0),
                    });
                    Some((ways.0.get(wave.id)?.clone(), offset, rect))
                })
                .collect();
            if draws.is_empty() {
                return None;
            }
            let mut view_uniform = eye.uniform(DIVISOR);
            // For the bend: from angles to shares of the screen.
            view_uniform.facet_f.x = eye.zoom;
            let low = eye.low(DIVISOR);
            let sides = ["shockwaves_near", "shockwaves_far"].map(|label| {
                let descriptor = TextureDescriptor {
                    label: Some(label),
                    size: Extent3d {
                        width: low.x,
                        height: low.y,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: TextureFormat::Rgba16Float,
                    usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                };
                texture_cache.get(&device, descriptor)
            });
            Some(ViewWaves {
                sides,
                msaa,
                bend,
                view_offset: uniforms.views.push(&view_uniform),
                draws,
            })
        })();
        match prepared {
            Some(waves) => {
                commands.entity(entity).insert(waves);
            }
            None => {
                commands.entity(entity).remove::<ViewWaves>();
            }
        }
    }
    uniforms.waves.write_buffer(&device, &queue);
    uniforms.views.write_buffer(&device, &queue);
}

pub(super) fn shockwave_pass(
    view: ViewQuery<(&ViewTarget, &ViewDepthStencilTexture, &ViewWaves)>,
    gpu: Option<Res<SmokeGpu>>,
    pipelines: Option<Res<WavePipelines>>,
    uniforms: Res<WaveUniforms>,
    pipeline_cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (Some(gpu), Some(pipelines)) = (gpu, pipelines) else {
        return;
    };
    let (target, depth, waves) = view.into_inner();
    let msaa = waves.msaa as usize;
    let (Some(march), Some(bend), Some(wave_binding), Some(view_binding), Some(depth_view)) = (
        pipeline_cache.get_render_pipeline(pipelines.marches[msaa]),
        pipeline_cache.get_render_pipeline(waves.bend),
        uniforms.waves.binding(),
        uniforms.views.binding(),
        depth.attachment.depth_stencil_views().depth_only_view(),
    ) else {
        return;
    };
    let device = ctx.render_device().clone();
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();

    let span = diagnostics.time_span(ctx.command_encoder(), "shock_march");
    let groups: Vec<_> = waves
        .draws
        .iter()
        .map(|(way, ..)| {
            device.create_bind_group(
                "shock_march",
                &pipeline_cache.get_bind_group_layout(&pipelines.layouts[msaa]),
                &BindGroupEntries::sequential((
                    wave_binding.clone(),
                    view_binding.clone(),
                    depth_view,
                    way,
                    &gpu.linear_clamp,
                )),
            )
        })
        .collect();
    {
        let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
            label: Some("shock_march"),
            color_attachments: &waves.sides.each_ref().map(|side| {
                Some(RenderPassColorAttachment {
                    view: &side.default_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(default()),
                        store: StoreOp::Store,
                    },
                })
            }),
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(march);
        for ((_, offset, rect), group) in waves.draws.iter().zip(&groups) {
            pass.set_bind_group(0, group, &[*offset, waves.view_offset]);
            pass.set_scissor_rect(rect.x, rect.y, rect.z - rect.x, rect.w - rect.y);
            pass.draw(0..3, 0..1);
        }
    }
    span.end(ctx.command_encoder());

    // From here the picture must be written back whole.
    let span = diagnostics.time_span(ctx.command_encoder(), "shock_bend");
    let picture = target.post_process_write();
    let group = device.create_bind_group(
        "shock_bend",
        &pipeline_cache.get_bind_group_layout(&pipelines.bend_layouts[msaa]),
        &BindGroupEntries::sequential((
            picture.source,
            &waves.sides[0].default_view,
            &waves.sides[1].default_view,
            &gpu.linear_clamp,
            view_binding,
            depth_view,
        )),
    );
    {
        let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
            label: Some("shock_bend"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: picture.destination,
                depth_slice: None,
                resolve_target: None,
                ops: default(),
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(bend);
        pass.set_bind_group(0, &group, &[waves.view_offset]);
        pass.draw(0..3, 0..1);
    }
    span.end(ctx.command_encoder());
}
