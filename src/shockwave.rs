//! Shockwaves: a thin shell of squeezed air that races out from a blast the
//! way smoke would spread ([`crate::spread`]), and bends the picture behind it.

use std::sync::Arc;

use bevy::{prelude::*, render::RenderApp, render::extract_resource::ExtractResource};

use crate::{
    SmokeClock, SmokeConfig,
    spread::{Fuse, Manner, Spread, Spreads, Way, age},
};

/// A blast's shockwave: it races out from the entity's position, stops at
/// walls, comes round corners and out of doorways, and bends what's seen
/// through it, like hot air moving very fast.
///
/// ```no_run
/// # use bevy::prelude::*;
/// # use bevy_smokescreen::prelude::*;
/// fn explode(mut commands: Commands) {
///     commands.spawn((Shockwave::grenade(), Transform::from_xyz(4.0, 0.1, 2.0)));
/// }
/// ```
///
/// It goes off where it's spawned: moving the entity after that doesn't move
/// it. The presets' sizes are for a world in metres.
///
/// It bends everything drawn in the world, smoke and fire too, but not a UI.
/// That takes a copy of the picture each frame one is in view, which nothing
/// else here needs: an app with no shockwaves never pays for it. A look: it
/// pushes nobody.
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct Shockwave {
    /// How far out it gets in the open, in world units.
    pub reach: f32,
    /// Seconds it takes to get there, slowing and weakening all the way.
    pub lifetime: f32,
    /// How strongly it bends the picture: 1 is plain to see, 0 is nothing.
    pub strength: f32,
    /// When it goes off.
    pub fuse: Fuse,
    /// Despawn the entity once it's over. One that's a
    /// [`Fireball`](crate::Fireball) too goes once both are, and one that's a
    /// [`Smoke`](crate::Smoke) when the smoke does.
    pub despawn_when_done: bool,
}

impl Default for Shockwave {
    fn default() -> Self {
        Self {
            reach: 7.0,
            lifetime: 0.16,
            strength: 0.7,
            fuse: Fuse::Now,
            despawn_when_done: true,
        }
    }
}

impl Shockwave {
    /// A hand grenade's: 7 m out in the open, gone in a sixth of a second.
    /// The same as `Shockwave::default()`.
    pub fn grenade() -> Self {
        Self::default()
    }

    /// A big bomb's: 24 m out in the open, in under half a second.
    pub fn bomb() -> Self {
        Self {
            reach: 24.0,
            lifetime: 0.42,
            strength: 1.0,
            ..default()
        }
    }

    /// The same wave, getting `reach` world units out in `lifetime` seconds.
    pub fn with_reach(mut self, reach: f32, lifetime: f32) -> Self {
        (self.reach, self.lifetime) = (reach, lifetime);
        self
    }

    /// The same wave, bending the picture this strongly.
    pub fn with_strength(mut self, strength: f32) -> Self {
        self.strength = strength;
        self
    }

    /// The same wave, going off when `fuse` says.
    pub fn with_fuse(mut self, fuse: Fuse) -> Self {
        self.fuse = fuse;
        self
    }
}

impl Spreads for Shockwave {
    // It's over once it has gone its reach, however narrow the way, so it
    // needs no room beyond that; and finer voxels than a fire's, to find its
    // way through a door from further off.
    const MANNER: Manner = Manner {
        grid: UVec3::new(64, 36, 64),
        open_share: 0.94,
        below: 0.2,
        keeps_corners: false,
    };

    fn reach(&self) -> f32 {
        self.reach
    }

    fn volume(&self) -> Option<f32> {
        None
    }

    fn corner_cost(&self) -> f32 {
        0.0
    }

    fn lifetime(&self) -> f32 {
        self.lifetime
    }

    fn seed(&self) -> Option<u32> {
        // It has no lumps to choose.
        Some(0)
    }

    fn fuse(&self) -> Fuse {
        self.fuse
    }

    fn despawns(&self) -> bool {
        self.despawn_when_done
    }
}

/// One wave as this frame draws it. In the internal frame.
#[derive(Clone)]
pub(crate) struct FrameWave {
    pub id: Entity,
    pub way: Arc<Way>,
    /// How far through its life it is, 0 to 1; below 0 before it goes off.
    pub through: f32,
    pub strength: f32,
}

/// Every wave there is, gone off or waiting.
#[derive(Resource, Clone, Default, ExtractResource)]
#[extract_app(RenderApp)]
pub(crate) struct WaveFrame(pub Vec<FrameWave>);

pub(crate) fn build_wave_frame(
    waves: Query<(Entity, &Shockwave, &Spread<Shockwave>)>,
    clock: Res<SmokeClock>,
    config: Res<SmokeConfig>,
    mut frame: ResMut<WaveFrame>,
) {
    frame.0.clear();
    frame.0.extend(waves.iter().filter_map(|(id, wave, spread)| {
        let way = spread.way.clone()?;
        let through = age(spread.since, &clock, config.tick_rate) / wave.lifetime.max(0.01);
        (through < 1.0).then_some(FrameWave {
            id,
            way,
            through,
            strength: wave.strength,
        })
    }));
}
