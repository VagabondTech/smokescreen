//! Explosions, one after another: a grenade in the open, a bomb in a house,
//! whose blast bursts out of the door and the window, and a fuel barrel that
//! burns instead of exploding.
//!
//! ```text
//! cargo run --release --example blasts
//! SMOKE_CAPTURE=out cargo run --release --example blasts   # pictures of each, then exit
//! ```

use std::time::Duration;

use bevy::{
    camera::Hdr,
    post_process::bloom::Bloom,
    prelude::*,
    render::view::screenshot::{Screenshot, save_to_disk},
    time::TimeUpdateStrategy,
};
use bevy_smokescreen::prelude::*;

/// Seconds from one blast to the next.
const EVERY: f32 = 3.0;

#[derive(Resource)]
struct Capture(String);

fn main() {
    let mut app = App::new();
    app.add_plugins((DefaultPlugins, SmokePlugin::default()))
        .insert_resource(ClearColor(Color::srgb(0.55, 0.68, 0.85)))
        .add_systems(Startup, setup)
        .add_systems(Update, (set_off, fade));
    if let Ok(dir) = std::env::var("SMOKE_CAPTURE") {
        std::fs::create_dir_all(&dir).ok();
        app.insert_resource(Capture(dir))
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(1.0 / 60.0)))
            .add_systems(Update, capture);
    }
    app.run();
}

fn setup(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>) {
    commands.spawn((
        Camera3d::default(),
        Hdr,
        Bloom::NATURAL,
        SmokeCamera::default(),
        Transform::from_xyz(-4.0, 2.6, 13.5).looking_at(Vec3::new(0.2, 2.2, 0.0), Vec3::Y),
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: light_consts::lux::OVERCAST_DAY * 7.0,
            shadow_maps_enabled: true,
            ..default()
        },
        SmokeSun,
        Transform::from_xyz(-6.0, 9.0, 7.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    // The ground, and a house 7 m wide with a door and a window. Blasts stop
    // at whatever is marked as an obstacle, as smoke does.
    let cube = meshes.add(Cuboid::from_length(1.0));
    let mut rough = |r, g, b| {
        materials.add(StandardMaterial {
            base_color: Color::srgb(r, g, b),
            perceptual_roughness: 1.0,
            reflectance: 0.1,
            ..default()
        })
    };
    let (walls, ground) = (rough(0.66, 0.58, 0.49), rough(0.44, 0.45, 0.41));
    let mut block = |middle: [f32; 3], size: [f32; 3], material: &Handle<StandardMaterial>| {
        commands.spawn((
            Mesh3d(cube.clone()),
            MeshMaterial3d(material.clone()),
            Transform::from_translation(middle.into()).with_scale(size.into()),
            SmokeObstacle,
        ));
    };
    block([0.0, -0.25, 0.0], [80.0, 0.5, 80.0], &ground);
    // Back, sides and roof.
    block([4.0, 1.6, -5.8], [7.0, 3.2, 0.4], &walls);
    block([0.7, 1.6, -3.0], [0.4, 3.2, 6.0], &walls);
    block([7.3, 1.6, -3.0], [0.4, 3.2, 6.0], &walls);
    block([4.0, 3.4, -3.0], [7.0, 0.4, 6.0], &walls);
    // The front: beside the door, between it and the window, beside that,
    // over both, and under the window.
    block([1.2, 1.6, -0.2], [1.4, 3.2, 0.4], &walls);
    block([4.0, 1.6, -0.2], [1.2, 3.2, 0.4], &walls);
    block([6.9, 1.6, -0.2], [1.2, 3.2, 0.4], &walls);
    block([4.0, 2.8, -0.2], [7.0, 0.8, 0.4], &walls);
    block([5.5, 0.5, -0.2], [1.8, 1.0, 0.4], &walls);
}

/// The light a blast throws, and how fast it goes.
#[derive(Component)]
struct Flash {
    half_life: f32,
}

fn set_off(mut commands: Commands, time: Res<Time>, mut count: Local<u32>) {
    if time.elapsed_secs() < EVERY * *count as f32 + 1.0 {
        return;
    }
    let (fire, wave, place, lumens, half_life) = match *count % 3 {
        0 => {
            let place = Vec3::new(-3.0, 0.1, 4.0);
            (Fireball::grenade(), Some(Shockwave::grenade()), place, 4e6, 0.03)
        }
        1 => {
            let place = Vec3::new(3.5, 0.2, -2.5);
            (Fireball::bomb(), Some(Shockwave::bomb()), place, 6e7, 0.06)
        }
        _ => {
            let place = Vec3::new(-5.0, 0.1, -3.0);
            (Fireball::fuel(), None, place, 3e7, 0.3)
        }
    };
    *count += 1;
    // Each has its own seed, or a blast in the same place looks the same.
    commands.spawn((fire.with_seed(*count), Transform::from_translation(place)));
    if let Some(wave) = wave {
        commands.spawn((wave, Transform::from_translation(place)));
    }
    // Neither lights the level itself.
    commands.spawn((
        Flash { half_life },
        PointLight {
            color: Color::srgb(1.0, 0.62, 0.3),
            intensity: lumens,
            range: 40.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_translation(place + Vec3::Y),
    ));
}

fn fade(mut commands: Commands, time: Res<Time>, mut flashes: Query<(Entity, &Flash, &mut PointLight)>) {
    for (entity, flash, mut light) in &mut flashes {
        light.intensity *= 0.5f32.powf(time.delta_secs() / flash.half_life);
        if light.intensity < 1e3 {
            commands.entity(entity).despawn();
        }
    }
}

/// Four pictures of each kind of blast, for `SMOKE_CAPTURE`.
fn capture(mut commands: Commands, dir: Res<Capture>, mut frame: Local<u32>, mut exit: MessageWriter<AppExit>) {
    *frame += 1;
    let every = (EVERY * 60.0) as u32;
    let (blast, since) = (*frame / every, *frame % every);
    if [64, 68, 78, 102].contains(&since) {
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(format!("{}/{blast}-{since}.png", dir.0)));
    }
    if blast == 3 {
        exit.write(AppExit::Success);
    }
}
