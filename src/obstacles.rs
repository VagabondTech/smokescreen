//! Level geometry from meshes: mark the level's entities with
//! [`SmokeObstacle`] and the plugin voxelises their meshes into the
//! [`SmokeLevel`](crate::SmokeLevel) on a background thread, whenever one is
//! added, moved or removed. If it's asked for, how wind goes round them
//! follows, on a background thread too.

use std::sync::Arc;

use bevy::{
    mesh::{Indices, Mesh, PrimitiveTopology, VertexAttributeValues},
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use smokescreen::{Level, Units, VoxelObstacles, Wind};

use crate::{
    SmokeConfig, SmokeLevel,
    setup::{Mistake, SetupWarnings},
};

/// Marks static level geometry smoke flows around: walls, floors, crates.
/// Put it on entities with a `Mesh3d` (the mesh data must stay in the main
/// world, which is the default). The plugin voxelises every marked mesh into
/// the [`SmokeLevel`](crate::SmokeLevel), so no collision code is needed.
///
/// It marks the entity's own mesh, not its children's. For a glTF level,
/// add it to the scene's mesh entities once the scene has spawned (an
/// observer for `WorldInstanceReady` on its `WorldAssetRoot`).
///
/// Include the floor: without it smoke has nothing to rest on. For
/// multiplayer, voxelise once and ship the result
/// ([`VoxelObstacles::to_bytes`]) so every machine has the same level.
///
/// Meshes are voxelised by their surfaces, and the way their triangles
/// face says which side is solid: smoke then fills right up to them. Bevy's
/// own shapes face outwards, as do most exported meshes. A single sheet
/// facing up (a `Plane3d`) counts as ground, solid all the way down, so use
/// a box for a raised floor with open air below it. Where triangles face
/// inwards (a room made of one box seen from inside), or a wall is a single
/// upright sheet, smoke stops up to half a voxel short of the surface.
///
/// [`SmokePlugin::wind_round_obstacles`](crate::SmokePlugin::wind_round_obstacles)
/// also works out how wind goes round them.
#[derive(Component, Clone, Copy, Debug, Default, Reflect)]
#[reflect(Component, Default, Debug)]
pub struct SmokeObstacle;

#[derive(Resource, Default)]
pub(crate) struct ObstacleBuild {
    task: Option<Task<VoxelObstacles>>,
    dirty: bool,
    wind: WindBuild,
    built: bool,
}

impl ObstacleBuild {
    /// Marked meshes are loading or being voxelised, or the wind round them is
    /// being worked out. Until the first level exists, new smokes wait for it,
    /// so they don't spread through walls that are about to.
    pub(crate) fn pending(&self) -> bool {
        self.task.is_some() || self.dirty || self.wind.task.is_some()
    }

    /// There has been a level made of marked meshes.
    pub(crate) fn built(&self) -> bool {
        self.built
    }
}

/// The wind round the marked meshes, if the plugin is to work it out. On a
/// large level that takes far longer than the voxels do. So the first level
/// waits for it, and has both, but once a mesh has moved its new voxels go in
/// at once: until the new wind is there, it blows as it did.
#[derive(Default)]
struct WindBuild {
    /// The newest of each.
    voxels: Option<Arc<VoxelObstacles>>,
    wind: Option<Arc<Wind>>,
    task: Option<Task<Wind>>,
    /// Nobody has started on the newest voxels' wind yet.
    due: bool,
}

impl WindBuild {
    /// Takes in voxels that have just been made, and a wind that is ready. If
    /// there was either, this is the level now.
    fn update(&mut self, voxels: Option<VoxelObstacles>, units: Units) -> Option<SmokeLevel> {
        let mut new = false;
        if let Some(voxels) = voxels {
            (self.voxels, self.due, new) = (Some(Arc::new(voxels)), true, true);
        }
        if let Some(wind) = self.task.as_mut().and_then(check_ready) {
            (self.wind, self.task, new) = (Some(Arc::new(wind)), None, true);
        }
        let voxels = self.voxels.clone()?;
        // One at a time: a door makes new voxels for as long as it moves.
        if self.due && self.task.is_none() {
            let voxels = voxels.clone();
            self.task = Some(AsyncComputeTaskPool::get().spawn(async move { voxels.wind_through(units) }));
            self.due = false;
        }
        let wind = self.wind.clone()?;
        new.then(|| SmokeLevel::new(WindyVoxels { voxels, wind }))
    }
}

/// The marked meshes' voxels, and a wind that may still be the one from before
/// some of them moved.
struct WindyVoxels {
    voxels: Arc<VoxelObstacles>,
    wind: Arc<Wind>,
}

impl Level for WindyVoxels {
    fn is_blocked(&self, center: Vec3, half_extent: f32) -> bool {
        self.voxels.is_blocked(center, half_extent)
    }
    fn is_inside(&self, point: Vec3) -> bool {
        self.voxels.is_inside(point)
    }
    fn air(&self, point: Vec3, wind: Vec3) -> Vec3 {
        self.wind.at(point, wind)
    }
    fn ray_hit(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> bool {
        self.voxels.ray_hit(origin, dir, max_dist)
    }
}

/// Rebuild the level when marked meshes change; install it when done.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn voxelise_obstacles(
    mut commands: Commands,
    mut build: ResMut<ObstacleBuild>,
    changed: Query<(), (With<SmokeObstacle>, Or<(Changed<GlobalTransform>, Changed<Mesh3d>)>)>,
    mut removed: RemovedComponents<SmokeObstacle>,
    obstacles: Query<(Entity, &Mesh3d, &GlobalTransform), With<SmokeObstacle>>,
    unmeshed: Query<Entity, (With<SmokeObstacle>, Without<Mesh3d>)>,
    meshes: Option<Res<Assets<Mesh>>>,
    // Both come with Bevy's asset plugins, which a server may leave out.
    asset_server: Option<Res<AssetServer>>,
    config: Res<SmokeConfig>,
    warnings: Res<SetupWarnings>,
) {
    if !changed.is_empty() || removed.read().count() > 0 {
        build.dirty = true;
    }
    let voxels = build.task.as_mut().and_then(check_ready);
    if voxels.is_some() {
        build.task = None;
    }
    let level = if config.wind_round_obstacles {
        build.wind.update(voxels, config.units)
    } else {
        voxels.map(SmokeLevel::new)
    };
    if let Some(level) = level {
        commands.insert_resource(level);
        build.built = true;
    }
    if !build.dirty || build.task.is_some() {
        return;
    }
    if !warnings.warned(Mistake::ObstacleWithoutMesh)
        && let Some(first) = unmeshed.iter().next()
    {
        let n = unmeshed.iter().len();
        warnings.warn(Mistake::ObstacleWithoutMesh, || {
            let which = if n == 1 {
                format!("an entity without a Mesh3d ({first}), so it adds")
            } else {
                format!("{n} entities without a Mesh3d (the first: {first}), so they add")
            };
            format!(
                "SmokeObstacle is on {which} nothing to the level. It marks an entity's own mesh, not its children's: for a glTF level, add it to the scene's mesh entities once the scene has spawned (an observer for WorldInstanceReady on its WorldAssetRoot)."
            )
        });
    }
    let (Some(meshes), Some(asset_server)) = (meshes, asset_server) else {
        return;
    };
    let mut triangles: Vec<[Vec3; 3]> = Vec::new();
    for (entity, handle, transform) in &obstacles {
        let Some(mesh) = meshes.get(&handle.0) else {
            // Still loading: try again next frame. One that failed never
            // will, and keeps the level from being built.
            if asset_server.load_state(handle.id()).is_failed() {
                warnings.warn(Mistake::MeshFailed, || {
                    let path = asset_server
                        .get_path(handle.id())
                        .map_or_else(|| "no path".into(), |p| p.to_string());
                    format!(
                        "A SmokeObstacle mesh failed to load ({path}, on {entity}), and the level is built only once every marked mesh has loaded: until then smokes wait for it (or keep the last level). Fix the asset, or take SmokeObstacle off that entity."
                    )
                });
            }
            return;
        };
        if !append_triangles(mesh, &transform.affine(), &mut triangles) {
            warnings.warn(Mistake::MeshWithoutTriangles, || {
                format!(
                    "A SmokeObstacle mesh (on {entity}) has no triangle data in the main world (is it a triangle list, loaded with RenderAssetUsages::MAIN_WORLD?); smoke ignores it."
                )
            });
        }
    }
    build.dirty = false;
    if triangles.is_empty() {
        return;
    }
    // The fills' voxels, in world units.
    let (voxel, up) = (config.world_voxel_size, config.units.up);
    build.task = Some(
        AsyncComputeTaskPool::get()
            .spawn(async move { VoxelObstacles::from_triangles(&triangles, voxel, voxel * 4.0, up) }),
    );
}

/// Add a mesh's triangles, transformed to the world. `false` if it has none
/// we can read. Their winding says which side is solid (see
/// [`VoxelObstacles::from_triangles`]), so a mirroring transform turns them
/// round to keep them facing outwards.
fn append_triangles(mesh: &Mesh, transform: &bevy::math::Affine3A, out: &mut Vec<[Vec3; 3]>) -> bool {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return false;
    }
    let Ok(Some(VertexAttributeValues::Float32x3(positions))) = mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION)
    else {
        return false;
    };
    let p = |i: usize| transform.transform_point3(Vec3::from(positions[i]));
    let mirrored = transform.matrix3.determinant() < 0.0;
    let mut push = |a: usize, b: usize, c: usize| {
        out.push(if mirrored {
            [p(a), p(c), p(b)]
        } else {
            [p(a), p(b), p(c)]
        });
    };
    match mesh.try_indices_option() {
        Ok(Some(indices)) => {
            let idx: Vec<usize> = match indices {
                Indices::U16(v) => v.iter().map(|&i| i as usize).collect(),
                Indices::U32(v) => v.iter().map(|&i| i as usize).collect(),
            };
            for &[a, b, c] in idx.as_chunks::<3>().0 {
                if [a, b, c].iter().all(|&i| i < positions.len()) {
                    push(a, b, c);
                }
            }
        }
        Ok(None) => {
            for i in (0..positions.len() - positions.len() % 3).step_by(3) {
                push(i, i + 1, i + 2);
            }
        }
        Err(_) => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::tasks::TaskPool;
    use smokescreen::{BoxObstacles, ObstacleBox};

    use super::*;

    /// A door that moves changes the smoke's level at once. The wind round it
    /// follows, and until it's there it blows as it did.
    #[test]
    fn new_voxels_dont_wait_for_their_wind() {
        AsyncComputeTaskPool::get_or_init(TaskPool::default);
        // Open ground with a wall across the wind, `x` metres along.
        let wall = |x: f32| {
            let wall = ObstacleBox::from_center_size(Vec3::new(x, 1.5, 0.0), Vec3::new(0.6, 3.0, 8.0));
            let (lo, hi) = (Vec3::new(-12.0, -0.6, -12.0), Vec3::new(12.0, 6.0, 12.0));
            VoxelObstacles::from_level(lo, hi, 0.3, &BoxObstacles::new(vec![wall]))
        };
        let blocked = |level: &SmokeLevel, x: f32| level.0.is_blocked(Vec3::new(x, 1.0, 0.0), 0.1);
        // How much of the wind there is right behind a wall at `x`.
        let behind = |level: &SmokeLevel, x: f32| level.0.air(Vec3::new(x + 0.7, 1.0, 0.0), Vec3::X).length();
        let (mut build, units) = (WindBuild::default(), Units::METRES_Y_UP);
        let wait = |build: &mut WindBuild| {
            for _ in 0..2000 {
                if let Some(level) = build.update(None, units) {
                    return level;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            panic!("no wind was worked out");
        };

        // The first level has both, or there's none yet.
        assert!(build.update(Some(wall(-6.0)), units).is_none());
        let first = wait(&mut build);
        assert!(blocked(&first, -6.0) && behind(&first, -6.0) < 0.5);
        assert!(build.update(None, units).is_none(), "nothing new");

        // It moves, and moves on before the wind is ready.
        for x in [0.0, 6.0] {
            let moved = build.update(Some(wall(x)), units).expect("the new voxels");
            assert!(blocked(&moved, x) && !blocked(&moved, -6.0));
            assert!(behind(&moved, 6.0) > 0.5, "the wind round {x} can't be known yet");
        }
        // Whatever was being worked out comes first, and then the newest.
        let mut last = wait(&mut build);
        while build.task.is_some() {
            assert!(blocked(&last, 6.0));
            last = wait(&mut build);
        }
        assert!(blocked(&last, 6.0) && behind(&last, 6.0) < 0.5 && behind(&last, -6.0) > 0.5);
        assert!(!build.due);
    }
}
