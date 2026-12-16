//! Start here: one smoke grenade in an empty scene. `minimal` is the next
//! step, with bullets, an explosion and a bot's line of sight.
//!
//! `cargo run --example basic`

use bevy::prelude::*;
use bevy_smokescreen::prelude::*;

fn main() {
    App::new()
        .add_plugins((DefaultPlugins, SmokePlugin::default()))
        .insert_resource(ClearColor(Color::srgb(0.55, 0.68, 0.85)))
        .add_systems(Startup, setup)
        .add_observer(pop_another)
        .run();
}

fn setup(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>) {
    commands.spawn((
        Camera3d::default(),
        bevy::camera::Hdr, // recommended: smoke's edges blend best in HDR
        SmokeCamera::HIGH, // draws the smoke, and sets its performance dial
        Transform::from_xyz(-4.0, 2.5, -9.0).looking_at(Vec3::new(0.0, 1.4, 0.0), Vec3::Y),
    ));
    commands.spawn((
        DirectionalLight::default(),
        SmokeSun, // the light that lights the smoke
        Transform::from_xyz(-8.0, 10.0, 1.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    // The floor. Smoke flows around every mesh marked `SmokeObstacle`.
    commands.spawn((
        Mesh3d(meshes.add(Plane3d::default().mesh().size(200.0, 200.0))),
        MeshMaterial3d(materials.add(Color::srgb(0.3, 0.3, 0.3))),
        SmokeObstacle,
    ));

    // A smoke grenade popping at the origin.
    commands.spawn((Smoke::grenade(), Transform::from_xyz(0.0, 0.0, 0.0)));
}

/// A grenade's smoke clears after 18 seconds: pop the next one.
fn pop_another(_: On<SmokeEnded>, mut commands: Commands) {
    commands.spawn((Smoke::grenade(), Transform::from_xyz(0.0, 0.0, 0.0)));
}
