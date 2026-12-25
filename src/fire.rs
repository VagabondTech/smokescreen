//! Fire: a blast's fire and smoke, which fills the level as smoke does
//! ([`crate::spread`]), out of doorways and round corners: thrown out at once,
//! or rolling and burning on.
//!
//! A fire is a look. It hides nobody from [`SmokeVision`](crate::SmokeVision)
//! and hurts nobody: those are the game's rules to make.

use std::sync::Arc;

use bevy::{prelude::*, render::RenderApp, render::extract_resource::ExtractResource};

use crate::{
    SmokeClock, SmokeConfig,
    spread::{Fuse, Manner, Spread, Spreads, Way, age},
};

/// A blast's fire at the entity's position: it bursts out, stops at walls,
/// flies on through doorways and round corners, and burns down into smoke that
/// thins away.
///
/// ```no_run
/// # use bevy::prelude::*;
/// # use bevy_smokescreen::prelude::*;
/// fn explode(mut commands: Commands) {
///     commands.spawn((Fireball::grenade(), Transform::from_xyz(4.0, 0.0, 2.0)));
/// }
/// ```
///
/// It goes off where it's spawned: moving the entity after that doesn't move
/// it. Send a [`Shockwave`](crate::Shockwave) ahead of it, and light the level
/// around it with a [`PointLight`] of your own: the plugin lights smoke with
/// that too. The presets' sizes are for a world in metres.
///
/// A smoke it's behind or inside hides it. To clear a hole in one, which it
/// then shows through, send a [`SmokeExplosion`](crate::SmokeExplosion) too.
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct Fireball {
    /// How much space it fills, in cubic world units. In a corridor the same
    /// fire runs further than in the open.
    pub volume: f32,
    /// Seconds it burns for. It has spread most of the way after a quarter
    /// of them.
    pub burn_time: f32,
    /// Seconds from when it's lit until the last of its smoke is gone.
    pub lifetime: f32,
    /// How hard it's thrown, from 0 to 1. At 0 it's burning fuel: it swells
    /// in round lumps that roll upwards and burn on. At 1 it's a high
    /// explosive: everything races out at once in streaks, leaves the middle
    /// empty, and thins and sinks.
    pub force: f32,
    /// The colour of its smoke. Dark for burning fuel, the ground's own
    /// colour for a grenade's.
    pub soot: Color,
    /// Multiplies how bright the fire is on an HDR camera, for bloom.
    pub brightness: f32,
    /// Seeds its shape. `None` takes one from its position, so the same
    /// blast looks the same on every machine.
    pub seed: Option<u32>,
    /// When it's lit.
    pub fuse: Fuse,
    /// Despawn the entity once it's over. One that's a
    /// [`Shockwave`](crate::Shockwave) too goes once both are, and one that's
    /// a [`Smoke`](crate::Smoke) when the smoke does.
    pub despawn_when_done: bool,
}

impl Default for Fireball {
    fn default() -> Self {
        Self {
            volume: 24.0,
            burn_time: 0.3,
            lifetime: 0.75,
            force: 1.0,
            soot: Color::linear_rgb(0.10, 0.092, 0.085),
            brightness: 1.0,
            seed: None,
            fuse: Fuse::Now,
            despawn_when_done: true,
        }
    }
}

impl Fireball {
    /// A hand grenade's: thrown some 2 m out in the open, and over within a
    /// second. The same as `Fireball::default()`.
    pub fn grenade() -> Self {
        Self::default()
    }

    /// A big bomb's: thrown some 8 m out in the open, and over soon after a
    /// second.
    pub fn bomb() -> Self {
        Self {
            volume: 1500.0,
            burn_time: 0.5,
            lifetime: 1.2,
            ..default()
        }
    }

    /// Burning fuel, a car's say: it swells some 6 m out in the open, rolls
    /// upwards and burns for a second, and its smoke lingers.
    pub fn fuel() -> Self {
        Self {
            volume: 720.0,
            burn_time: 0.95,
            lifetime: 2.6,
            force: 0.0,
            soot: Color::linear_rgb(0.055, 0.05, 0.047),
            ..default()
        }
    }

    /// The same fire, filling `volume` (cubic world units).
    pub fn with_volume(mut self, volume: f32) -> Self {
        self.volume = volume;
        self
    }

    /// The same fire, burning for `burn_time` seconds and gone `lifetime`
    /// seconds after it's lit.
    pub fn with_times(mut self, burn_time: f32, lifetime: f32) -> Self {
        (self.burn_time, self.lifetime) = (burn_time, lifetime);
        self
    }

    /// The same fire, thrown this hard: from 0, burning fuel, to 1, a high
    /// explosive.
    pub fn with_force(mut self, force: f32) -> Self {
        self.force = force;
        self
    }

    /// The same fire, whose smoke is `soot`.
    pub fn with_soot(mut self, soot: Color) -> Self {
        self.soot = soot;
        self
    }

    /// The same fire, shaped by `seed`.
    pub fn with_seed(mut self, seed: u32) -> Self {
        self.seed = Some(seed);
        self
    }

    /// The same fire, lit when `fuse` says.
    pub fn with_fuse(mut self, fuse: Fuse) -> Self {
        self.fuse = fuse;
        self
    }
}

impl Spreads for Fireball {
    const MANNER: Manner = Manner {
        grid: UVec3::new(48, 28, 48),
        open_share: 0.6,
        below: 0.25,
        keeps_corners: true,
    };

    fn reach(&self) -> f32 {
        // As half a ball on the ground.
        (self.volume.max(0.0) * 1.5 / std::f32::consts::PI).cbrt()
    }

    fn volume(&self) -> Option<f32> {
        Some(self.volume)
    }

    fn corner_cost(&self) -> f32 {
        // Fire rolls round a corner, but what's thrown flies past it.
        0.3 + 1.5 * self.force.clamp(0.0, 1.0)
    }

    fn lifetime(&self) -> f32 {
        self.lifetime
    }

    fn seed(&self) -> Option<u32> {
        self.seed
    }

    fn fuse(&self) -> Fuse {
        self.fuse
    }

    fn despawns(&self) -> bool {
        self.despawn_when_done
    }
}

/// One fire as this frame draws it. In the internal frame.
#[derive(Clone)]
pub(crate) struct FrameFire {
    pub id: Entity,
    pub way: Arc<Way>,
    /// Seconds since it was lit; below 0 before.
    pub age: f32,
    pub burn_time: f32,
    pub lifetime: f32,
    pub force: f32,
    pub soot: Vec3,
    pub brightness: f32,
    pub seed: f32,
}

/// Every fire there is, lit or waiting (a waiting one's way is uploaded ahead
/// of time).
#[derive(Resource, Clone, Default, ExtractResource)]
#[extract_app(RenderApp)]
pub(crate) struct FireFrame(pub Vec<FrameFire>);

pub(crate) fn build_fire_frame(
    fires: Query<(Entity, &Fireball, &Spread<Fireball>)>,
    clock: Res<SmokeClock>,
    config: Res<SmokeConfig>,
    mut frame: ResMut<FireFrame>,
) {
    frame.0.clear();
    frame.0.extend(fires.iter().filter_map(|(id, fire, spread)| {
        let way = spread.way.clone()?;
        let age = age(spread.since, &clock, config.tick_rate);
        (age < fire.lifetime).then(|| FrameFire {
            id,
            way,
            age,
            burn_time: fire.burn_time.max(0.02),
            lifetime: fire.lifetime.max(0.03),
            force: fire.force.clamp(0.0, 1.0),
            soot: fire.soot.to_linear().to_vec3(),
            brightness: fire.brightness.max(0.0),
            seed: (smokescreen::math::hash_u32(spread.seed) >> 8) as f32 / (1u32 << 24) as f32,
        })
    }));
}
