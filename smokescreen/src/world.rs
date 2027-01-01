//! All the clouds of a match: pops, holes, ticks and queries.

use std::sync::Arc;

use glam::{UVec3, Vec3};

use crate::{
    chords::{ChordBounds, ChordField, CoreField, CrystalField},
    downwind::{Around, Between, Downwind, WindGrowth, hole_gone},
    facets::{FacetField, FacetRule, FacetSettings, LivePuff},
    fill::{CloudShape, FillJob, FillSpec, Source, Work},
    holes::{HoleKind, HoleSettings, HoleShape, Impact, holes_near},
    level::Level,
    math::{boxes_overlap, clip_segment, distance_to_segment, hash_u32, safe_recip, slab},
    reach::reaches,
    timeline::{DensityTable, Timeline},
    units::Units,
    volume::{VolumeField, VolumeSteps},
};

/// The rules: everything that decides a cloud's shape and what it hides.
/// Every machine in a match must use the same tuning.
///
/// Lengths are in the caller's units, volumes in cubic caller units, times in
/// seconds. Build one with [`Tuning::new`], which converts the defaults to
/// your units.
#[derive(Clone, Debug, PartialEq)]
pub struct Tuning {
    /// Voxels per cloud along each axis (across, up, across). Rounded up to
    /// multiples of 4.
    pub grid_dims: UVec3,
    /// The same for clouds that grow with the wind
    /// ([`CloudSpec::wind_growth`]), which need more room. What doesn't fit in
    /// there thins out towards its sides.
    pub wind_grid_dims: UVec3,
    /// Voxel edge length.
    pub voxel_size: f32,
    /// Default cloud volume. The fill stops once this much is filled, so a
    /// cloud in a corridor runs further than one in the open.
    pub volume: f32,
    /// Cost multiplier for spreading upwards. Above 1 makes the cloud flatter
    /// and wider.
    pub up_cost: f32,
    /// Cost multiplier for spreading downwards. Below 1 lets smoke pour off
    /// ledges.
    pub down_cost: f32,
    /// Amplitude (0..1) of the low-frequency noise on spreading costs, which
    /// makes the outline lumpy instead of a perfect dome.
    pub lumpiness: f32,
    /// Size of the lumps.
    pub lump_size: f32,
    /// Fraction of the grid height below the detonation point.
    pub floor_fraction: f32,
    /// Default timeline.
    pub timeline: Timeline,
    /// Shape of faceted clouds.
    pub facets: FacetSettings,
    /// What counts as cloud in a faceted cloud's rule.
    pub facet_rule: FacetRule,
    /// How far apart a volumetric cloud's rule samples a line: every voxel,
    /// or every half voxel for checks that count a little more precisely
    /// and cost about 1.5 times as much.
    pub volume_steps: VolumeSteps,
    /// Shape of crystal clouds. `blend` is ignored: crystals never merge.
    pub crystals: FacetSettings,
    /// Bullet and explosion holes; `None` turns them off.
    pub holes: Option<HoleSettings>,
    /// Holes per cloud. Beyond this the oldest open ones stop counting.
    /// `bevy_smokescreen` draws up to 512 at once across its smokes: 16
    /// for each of 32.
    pub max_holes_per_cloud: usize,
    /// Most clouds at once. Past this the oldest stop counting (renderers
    /// stop drawing them too), so a renderer that can draw this many never
    /// leaves a cloud that blocks sight undrawn. `bevy_smokescreen` draws up to 32.
    pub max_clouds: usize,
    /// A line of sight is blocked once it passes through this much cloud,
    /// every cloud it crosses added up. 0 blocks on any contact, which suits
    /// the crystal style: what players see is then exactly what blocks.
    pub sight_threshold: f32,
}

impl Tuning {
    /// Defaults, in metres: a CS2-sized 90 m³ cloud of 0.3 m voxels, blocking
    /// sight through 0.8 m of cloud.
    pub fn metric() -> Self {
        Self {
            grid_dims: UVec3::new(48, 24, 48),
            wind_grid_dims: UVec3::new(64, 24, 64),
            voxel_size: 0.3,
            volume: 90.0,
            up_cost: 1.4,
            down_cost: 0.9,
            lumpiness: 0.3,
            lump_size: 1.6,
            floor_fraction: 0.25,
            timeline: Timeline::default(),
            facets: FacetSettings::metric(),
            facet_rule: FacetRule::Exact,
            volume_steps: VolumeSteps::Voxel,
            crystals: FacetSettings::crystal(),
            holes: Some(HoleSettings::metric()),
            max_holes_per_cloud: 16,
            max_clouds: 32,
            sight_threshold: 0.8,
        }
    }

    /// The defaults converted to `units`.
    pub fn new(units: &Units) -> Self {
        Self::metric().map_lengths(|l| units.length_from_internal(l), |v| units.volume_from_internal(v))
    }

    fn map_lengths(&self, length: impl Fn(f32) -> f32 + Copy, volume: impl Fn(f32) -> f32) -> Self {
        Self {
            voxel_size: length(self.voxel_size),
            volume: volume(self.volume),
            lump_size: length(self.lump_size),
            facets: self.facets.map_lengths(length),
            crystals: self.crystals.map_lengths(length),
            holes: self.holes.map(|h| h.map_lengths(length)),
            sight_threshold: length(self.sight_threshold),
            ..self.clone()
        }
    }

    /// In metres, with the grids rounded to multiples of 4.
    fn to_internal(&self, units: &Units) -> Self {
        let mut t = self.map_lengths(|l| units.length_to_internal(l), |v| units.volume_to_internal(v));
        for dims in [&mut t.grid_dims, &mut t.wind_grid_dims] {
            *dims = (dims.max(UVec3::splat(8)) + 3) / 4 * 4;
        }
        t.voxel_size = t.voxel_size.max(1e-3);
        t
    }
}

/// Everything a [`Smokes`] world needs to know up front.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// The caller's units and up axis: every position, length and result
    /// the world takes or gives is in them.
    pub units: Units,
    /// Simulation ticks per second.
    pub tick_rate: f32,
    /// How clouds spread, look and block sight, in [`Self::units`].
    pub tuning: Tuning,
    /// Work units per tick spent on unfinished fills, about 10 ns each plus
    /// [`Self::level_query_units`] per level query. If a fill would still be
    /// running when its cloud starts ([`Timeline::start`]), the budget grows
    /// to spread what is left evenly over the ticks until then; a fill still
    /// unfinished at that point is finished on the spot. Performance only:
    /// the finished cloud is the same whatever the budget.
    ///
    /// With the default tuning a volumetric fill is about 260,000 units and
    /// a faceted one about 660,000, so at 128 ticks a second the default
    /// budget needs about 0.1 s for a volumetric fill and 0.26 s for a
    /// faceted one. With the default [`Timeline::start`] of 0.1 s, faceted
    /// fills therefore run at about two and a half times the budget: give
    /// faceted clouds a later start to keep to it.
    ///
    /// A cloud that grows with the wind ([`CloudSpec::wind_growth`]) is filled
    /// again every second, which comes on top of this: about 11,000 units a
    /// tick for each such cloud at 128 ticks a second, whatever the budget.
    pub fill_budget: u32,
    /// Work units charged per level query (default 4, about 40 ns):
    /// [`crate::Level::is_blocked`], [`crate::Level::is_inside`] or
    /// [`crate::Level::air`].
    pub level_query_units: u32,
    /// Ticks after a cloud or hole has ended that it is kept, so a renderer
    /// drawing slightly in the past still sees it.
    pub history_ticks: u64,
    /// Ticks whose per-tick state is cached (the newest simulation tick, the
    /// tick being drawn, ...).
    pub cached_ticks: usize,
}

impl Config {
    /// Default tuning in `units`, a 0.2 ms fill budget per tick and a second
    /// of history.
    pub fn new(units: Units, tick_rate: f32) -> Self {
        Self {
            units,
            tick_rate,
            tuning: Tuning::new(&units),
            fill_budget: 20_000,
            level_query_units: 4,
            history_ticks: tick_rate.max(1.0).ceil() as u64,
            cached_ticks: 4,
        }
    }

    /// Checks the settings that would otherwise make nonsense: every number
    /// must be finite; [`Self::tick_rate`], [`Units::metres_per_unit`],
    /// [`Tuning::voxel_size`] and [`Tuning::volume`] above 0;
    /// [`Tuning::floor_fraction`] from 0 to 1; and [`Tuning::grid_dims`] and
    /// [`Tuning::wind_grid_dims`] at most [`MAX_GRID_VOXELS`] voxels each once
    /// rounded up to multiples of 4. Any other value is allowed.
    /// [`Smokes::new`] and [`fill_cloud`] panic with the error; call this first
    /// to handle it yourself (a configuration read from a file, say).
    pub fn validate(&self) -> Result<(), ConfigError> {
        let t = &self.tuning;
        for (field, value) in [
            ("tick_rate", self.tick_rate),
            ("units.metres_per_unit", self.units.metres_per_unit),
            ("tuning.voxel_size", t.voxel_size),
            ("tuning.volume", t.volume),
        ] {
            if !(value.is_finite() && value > 0.0) {
                return Err(ConfigError::new(field.into(), format!("{value}: it must be above 0")));
            }
        }
        if !(0.0..=1.0).contains(&t.floor_fraction) {
            return Err(ConfigError::new(
                "tuning.floor_fraction".into(),
                format!("{}: it must be from 0 to 1", t.floor_fraction),
            ));
        }
        let finite = |field: &dyn Fn() -> String, value: f32| {
            if value.is_finite() {
                Ok(())
            } else {
                Err(ConfigError::new(field(), format!("{value}: it must be finite")))
            }
        };
        for (name, value) in [
            ("up_cost", t.up_cost),
            ("down_cost", t.down_cost),
            ("lumpiness", t.lumpiness),
            ("lump_size", t.lump_size),
            ("sight_threshold", t.sight_threshold),
        ] {
            finite(&|| format!("tuning.{name}"), value)?;
        }
        for (name, value) in t.timeline.numbers() {
            finite(&|| format!("tuning.timeline.{name}"), value)?;
        }
        for (settings, f) in [("facets", &t.facets), ("crystals", &t.crystals)] {
            for (name, value) in f.numbers() {
                finite(&|| format!("tuning.{settings}.{name}"), value)?;
            }
        }
        for (name, value) in t.holes.iter().flat_map(HoleSettings::numbers) {
            finite(&|| format!("tuning.holes.{name}"), value)?;
        }
        for (field, given) in [
            ("tuning.grid_dims", t.grid_dims),
            ("tuning.wind_grid_dims", t.wind_grid_dims),
        ] {
            // As the world rounds them.
            let dims = (given.max(UVec3::splat(8)).as_u64vec3() + 3) / 4 * 4;
            let voxels = dims.x.saturating_mul(dims.y).saturating_mul(dims.z);
            if voxels > MAX_GRID_VOXELS {
                return Err(ConfigError::new(
                    field.into(),
                    format!(
                        "{} × {} × {} ({voxels} voxels in multiples of 4): a cloud's grid may have at most {MAX_GRID_VOXELS}",
                        given.x, given.y, given.z
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// The most voxels [`Tuning::grid_dims`] or [`Tuning::wind_grid_dims`] may give
/// a cloud's grid, once rounded up to multiples of 4: 2^24, about 300 times the
/// default's.
pub const MAX_GRID_VOXELS: u64 = 1 << 24;

/// Why [`Config::validate`] refused a configuration: which setting, and
/// what it must be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    field: String,
    message: String,
}

impl ConfigError {
    fn new(field: String, problem: String) -> Self {
        let message = format!("Config::{field} is {problem}");
        Self { field, message }
    }

    /// The setting at fault, as a path from the [`Config`]: `tick_rate`,
    /// `units.metres_per_unit`, `tuning.timeline.lifetime` and so on.
    pub fn field(&self) -> &str {
        &self.field
    }
}

impl core::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

/// How a cloud is shaped. All three styles share the fill, timeline, holes
/// and rule; only what counts as cloud differs.
///
/// Later versions may add styles, so a `match` on it needs a `_` arm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Style {
    /// A soft density field. The amount of cloud along a segment is its
    /// density integrated along it (metres of full-density cloud).
    #[default]
    Volumetric,
    /// Hard-edged tumbling polyhedral puffs merged like metaballs. The amount
    /// of cloud along a segment is the length of it inside the puffs (or
    /// their cores, see [`FacetRule`]).
    ///
    /// Experimental: `bevy_smokescreen` draws it by sphere tracing, which
    /// costs 10 to 40 times what a volumetric smoke costs on the GPU, and
    /// bullet tunnels make it about three times dearer again. At the cheaper
    /// steps of the plugin's quality dial, tunnels you can see right through
    /// come out a few pixels wider than at the best. The label is about
    /// drawing it: its simulation and rule are no less finished than the
    /// other styles'.
    Faceted,
    /// Hard-edged tumbling polyhedra that don't merge: cheap to draw as plain
    /// meshes and to check exactly. Holes shrink whole puffs out of the way.
    /// The amount of cloud along a segment is the length of it inside them.
    Crystal,
}

/// What a cloud spreads from. Positions and lengths in the caller's units
/// and axes. Later versions may add shapes, so a `match` on it needs a `_`
/// arm.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum CloudSource {
    /// From its origin: a grenade.
    #[default]
    Point,
    /// From every point of the segment from its origin to `end`: a smoke
    /// wall. It can lie right on the floor, or up to a voxel under it. The
    /// parts of it inside a wall give no smoke.
    Line {
        /// The segment's other end.
        end: Vec3,
    },
    /// From every open point of the box centred on its origin, its edges
    /// along the caller's axes: a fog bank, a gas-filled room. The box must
    /// fit the fill grid ([`Tuning::grid_dims`]); set the cloud's volume to
    /// about the box's.
    Box {
        /// Half the box's size along each axis.
        half_extents: Vec3,
    },
}

/// A cloud: where, when and how it popped. This is all a server has to send.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CloudSpec {
    /// Where the grenade came to rest, in the caller's units.
    pub origin: Vec3,
    /// The tick it popped at: its timeline counts from here.
    pub pop_tick: u64,
    /// Seeds the fill's lumps and the puffs' shapes and spin
    /// ([`CloudSpec::seed_from_origin`] makes one from the origin).
    pub seed: u32,
    /// What it looks like, and so what the rule counts.
    pub style: Style,
    /// What it spreads from (the origin by default).
    pub source: CloudSource,
    /// How it grows with the wind ([`Smokes::wind`]). `None`, the default, for
    /// a cloud that stays as its grenade filled it. Volumetric clouds only.
    pub wind_growth: Option<WindGrowth>,
    /// Volume instead of [`Tuning::volume`].
    pub volume: Option<f32>,
    /// Timeline instead of [`Tuning::timeline`].
    pub timeline: Option<Timeline>,
}

impl CloudSpec {
    /// A grenade at `origin` popping at `pop_tick`, with the tuning's volume
    /// and timeline.
    pub fn new(origin: Vec3, pop_tick: u64, seed: u32, style: Style) -> Self {
        Self {
            origin,
            pop_tick,
            seed,
            style,
            source: CloudSource::Point,
            wind_growth: None,
            volume: None,
            timeline: None,
        }
    }

    /// The same cloud spreading from `source`.
    pub fn with_source(mut self, source: CloudSource) -> Self {
        self.source = source;
        self
    }

    /// The same cloud, growing with the wind.
    pub fn with_wind_growth(mut self, growth: WindGrowth) -> Self {
        self.wind_growth = Some(growth);
        self
    }

    /// The same cloud filling `volume` (in cubic caller units) instead of
    /// [`Tuning::volume`].
    pub fn with_volume(mut self, volume: f32) -> Self {
        self.volume = Some(volume);
        self
    }

    /// The same cloud on `timeline` instead of [`Tuning::timeline`].
    pub fn with_timeline(mut self, timeline: Timeline) -> Self {
        self.timeline = Some(timeline);
        self
    }

    /// How it grows with the wind, if it does: only volumetric clouds can.
    #[doc(hidden)]
    pub fn grows(&self) -> Option<WindGrowth> {
        self.wind_growth.filter(|_| self.style == Style::Volumetric)
    }

    /// A seed made from the origin's bits, so the same throw gives the same
    /// cloud everywhere.
    pub fn seed_from_origin(origin: Vec3) -> u32 {
        hash_u32(origin.x.to_bits() ^ origin.y.to_bits().rotate_left(11) ^ origin.z.to_bits().rotate_left(22))
    }
}

/// A cloud's handle within one [`Smokes`] world. Handles count up in the
/// order clouds are added, so they aren't shared between machines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CloudId(pub(crate) u64);

/// What a filled cloud's per-tick states share: its fill, and what it was
/// added with. Made once, when the fill is done, so a state needs only a
/// pointer to it and stays whole whatever the world does afterwards.
struct Filled {
    shape: Arc<CloudShape>,
    spec: CloudSpec,
    timeline: Timeline,
}

struct Ready {
    filled: Arc<Filled>,
    /// Faceted: seconds after the pop when each puff pops in.
    arrival: Vec<f32>,
    bounds: (Vec3, Vec3),
}

impl Ready {
    fn new(shape: Arc<CloudShape>, spec: CloudSpec, timeline: Timeline) -> Self {
        let bounds = shape.bounds();
        let arrival = arrival_times(&shape, &timeline);
        Self {
            filled: Arc::new(Filled { shape, spec, timeline }),
            arrival,
            bounds,
        }
    }
}

enum Fill {
    Pending(Box<FillJob>),
    Ready(Ready),
}

struct Cloud {
    id: CloudId,
    spec: CloudSpec,
    timeline: Timeline,
    /// First tick at which the cloud has started to grow (the fill's
    /// deadline).
    start_tick: u64,
    /// First tick at which it is gone.
    end_tick: u64,
    /// The first fill; the only one, unless it grows with the wind.
    fill: Fill,
    downwind: Option<Box<Downwind>>,
}

impl Cloud {
    #[inline]
    fn age(&self, tick: u64, rate: f32) -> Option<f32> {
        (tick >= self.spec.pop_tick).then(|| (tick - self.spec.pop_tick) as f32 / rate)
    }

    fn ready(&self) -> Option<&Ready> {
        match &self.fill {
            Fill::Ready(r) => Some(r),
            Fill::Pending(_) => None,
        }
    }
}

#[derive(Clone, Debug)]
struct HoleEntry {
    tick: u64,
    /// Orders holes of the same tick, independently of arrival order.
    key: u64,
    kind: HoleKind,
    /// The impact as it was given, in the caller's units: converting `kind`
    /// back wouldn't always give the same bits.
    given: Impact,
    /// An explosion's: see [`Smokes::find_reaches`].
    reaches: Vec<Reach>,
}

/// What an explosion does to a cloud near it.
#[derive(Clone, Copy, Debug)]
struct Reach {
    cloud: CloudId,
    /// It clears smoke there.
    clears: bool,
    /// How fast the air takes the smoke along there, if it grows with the wind
    /// (metres a second).
    taken: Vec3,
}

fn hole_key(kind: &HoleKind) -> u64 {
    let words: [u32; 7] = match *kind {
        HoleKind::Bullet { start, end } => [
            1,
            start.x.to_bits(),
            start.y.to_bits(),
            start.z.to_bits(),
            end.x.to_bits(),
            end.y.to_bits(),
            end.z.to_bits(),
        ],
        HoleKind::Explosion { center, radius, crisp } => [
            2,
            center.x.to_bits(),
            center.y.to_bits(),
            center.z.to_bits(),
            radius.to_bits(),
            crisp as u32,
            0,
        ],
    };
    let (mut a, mut b) = (0x243f_6a88_u32, 0x85a3_08d3_u32);
    for w in words {
        a = hash_u32(a ^ w);
        b = hash_u32(b.rotate_left(5) ^ w ^ a);
    }
    ((a as u64) << 32) | b as u64
}

/// One cloud at one tick: its growth, holes and (faceted) puffs. It points
/// at what the queries read of its cloud (the fill, spec and timeline), so a
/// tick's states answer on their own, whatever the world does afterwards.
#[derive(Clone, Default)]
#[doc(hidden)]
pub struct CloudState {
    pub id: CloudId,
    /// Seconds since the pop.
    pub age: f32,
    /// [`Timeline::growth`] at this age.
    pub growth: f32,
    /// [`Timeline::dissolve`] at this age.
    pub dissolve: f32,
    /// Volumetric: the density of every fill-distance byte at this age,
    /// which samples interpolate (see [`DensityTable`]). Faceted and crystal
    /// clouds have the empty table.
    pub(crate) density: DensityTable,
    /// Box containing everything the cloud can occupy (internal frame).
    pub bounds: (Vec3, Vec3),
    /// Box containing everything it occupies at this tick, or `None` if
    /// nothing (internal frame). Smaller than `bounds` while it grows and
    /// fades.
    pub active: Option<(Vec3, Vec3)>,
    /// What a cloud that grows with the wind is at this tick, and how far its
    /// smoke has gone by now, on the whole (internal frame).
    pub between: Option<Between>,
    pub gone: Vec3,
    /// Open holes, oldest first (internal frame; bullets clipped to the
    /// cloud).
    pub holes: Vec<HoleShape>,
    /// Faceted and crystal: every puff's size and orientation (internal
    /// frame).
    pub live: Vec<LivePuff>,
    /// What its cloud's states share; `None` only in a state not yet
    /// filled in.
    filled: Option<Arc<Filled>>,
}

/// Everything but the fill, which is megabytes of voxels.
impl core::fmt::Debug for CloudState {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CloudState")
            .field("id", &self.id)
            .field("age", &self.age)
            .field("growth", &self.growth)
            .field("dissolve", &self.dissolve)
            .field("bounds", &self.bounds)
            .field("active", &self.active)
            .field("holes", &self.holes)
            .field("live", &self.live)
            .field("spec", &self.filled.as_ref().map(|f| f.spec))
            .field("timeline", &self.filled.as_ref().map(|f| f.timeline))
            .finish_non_exhaustive()
    }
}

impl Default for CloudId {
    fn default() -> Self {
        CloudId(u64::MAX)
    }
}

struct Snapshot {
    tick: u64,
    generation: u64,
    stamp: u64,
    len: usize,
    states: Vec<CloudState>,
    /// Clouds present past [`Tuning::max_clouds`], left out (the oldest).
    uncounted: usize,
    /// A faceted cloud is present whose puffs are big enough for the chord
    /// bounds to be worth trying (see `View::facet_bounds`).
    facets_to_bound: bool,
    broad: BroadPhase,
}

/// Cells per axis of a [`BroadPhase`] grid.
const BROAD_CELLS: usize = 16;

/// Padding of a query's box when it asks the grid: a segment's end lies
/// within rounding of where its slab tests put it, so the candidates are
/// a superset either way and the answers are exactly those of looking at
/// every cloud.
const BROAD_PAD: Vec3 = Vec3::splat(1e-3);

/// Which clouds a query has to look at: a coarse grid over the clouds'
/// boxes (across and along; the up axis is ignored), each cell holding a
/// bit per cloud whose box overlaps it. A segment looks at the clouds in
/// the cells its own box covers, in index order, so the sums and early
/// stops are exactly those of looking at every cloud: a cloud the segment
/// crosses overlaps every cell its box and the segment's box share, and the
/// clouds the grid leaves out would have failed the box test anyway.
#[derive(Default)]
struct BroadPhase {
    /// Corner of the grid (x, z) and cells per metre.
    min: [f32; 2],
    inv_cell: [f32; 2],
    /// Per cell, a bit per state index (x fastest). Empty when there are
    /// no clouds, or more than a mask holds: then every cloud is looked at.
    masks: Vec<u64>,
    all: bool,
}

/// The states a query must look at (see [`BroadPhase`]).
#[derive(Clone, Copy)]
enum Candidates {
    All,
    /// A bit per state index.
    Mask(u64),
}

impl BroadPhase {
    fn build(&mut self, states: &[CloudState]) {
        self.masks.clear();
        self.all = states.len() > 64;
        if states.is_empty() || self.all {
            return;
        }
        let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
        for st in states {
            lo = lo.min(st.bounds.0);
            hi = hi.max(st.bounds.1);
        }
        self.min = [lo.x, lo.z];
        // Cells at least a millimetre across, so a point maps to one cell.
        let n = BROAD_CELLS as f32;
        self.inv_cell = [n / (hi.x - lo.x).max(1e-3), n / (hi.z - lo.z).max(1e-3)];
        self.masks.resize(BROAD_CELLS * BROAD_CELLS, 0);
        for (i, st) in states.iter().enumerate() {
            let (x0, x1) = self.span(0, st.bounds.0.x, st.bounds.1.x);
            let (z0, z1) = self.span(1, st.bounds.0.z, st.bounds.1.z);
            for z in z0..=z1 {
                for x in x0..=x1 {
                    self.masks[x + BROAD_CELLS * z] |= 1 << i;
                }
            }
        }
    }

    /// The cells (inclusive, clamped to the grid) an interval covers along
    /// an axis.
    #[inline]
    fn span(&self, axis: usize, lo: f32, hi: f32) -> (usize, usize) {
        let cell =
            |v: f32| (((v - self.min[axis]) * self.inv_cell[axis]).floor() as i32).clamp(0, BROAD_CELLS as i32 - 1);
        (cell(lo) as usize, cell(hi) as usize)
    }

    /// The clouds whose boxes the box `lo..hi` could touch.
    #[inline]
    fn candidates(&self, lo: Vec3, hi: Vec3) -> Candidates {
        if self.all {
            return Candidates::All;
        }
        if self.masks.is_empty() {
            return Candidates::Mask(0);
        }
        let (x0, x1) = self.span(0, lo.x, hi.x);
        let (z0, z1) = self.span(1, lo.z, hi.z);
        let mut mask = 0;
        for z in z0..=z1 {
            for x in x0..=x1 {
                mask |= self.masks[x + BROAD_CELLS * z];
            }
        }
        Candidates::Mask(mask)
    }
}

/// Call `visit` on the candidate states in index order until it returns
/// `Some`, and return that.
#[inline]
fn visit_candidates<T>(
    states: &[CloudState],
    candidates: Candidates,
    mut visit: impl FnMut(&CloudState) -> Option<T>,
) -> Option<T> {
    match candidates {
        Candidates::All => states.iter().find_map(visit),
        Candidates::Mask(mut mask) => {
            while mask != 0 {
                let i = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                if let Some(out) = visit(&states[i]) {
                    return Some(out);
                }
            }
            None
        }
    }
}

/// Every cloud of a match, and the gameplay queries against them.
///
/// The caller supplies the ticks: a cloud at tick `t` is a pure function of
/// its [`CloudSpec`], the level, the [`Tuning`] and `t`, so every machine
/// that is told about a pop (or a hole) computes the same cloud.
///
/// ```
/// use smokescreen::*;
/// use glam::Vec3;
///
/// let config = Config::new(Units::METRES_Y_UP, 128.0);
/// let mut smokes = Smokes::new(config, FlatGround::default());
/// smokes.pop(CloudSpec::new(Vec3::ZERO, 100, 7, Style::Faceted));
/// // Every tick: spend the fill budget, then query.
/// for tick in 100..400 {
///     smokes.advance(tick);
/// }
/// let eye = Vec3::new(-10.0, 1.5, 0.0);
/// let target = Vec3::new(10.0, 1.5, 0.0);
/// assert!(smokes.blocks_sight(eye, target, 400));
/// assert!(smokes.occlusion(eye, target, 400) > 2.0);
/// ```
pub struct Smokes<L> {
    config: Config,
    /// The tuning in metres.
    internal: Tuning,
    level: L,
    clouds: Vec<Cloud>,
    /// Sorted by (tick, key).
    holes: Vec<HoleEntry>,
    /// The wind over open ground from each tick on, sorted by tick.
    winds: Vec<(u64, Vec3)>,
    next_id: u64,
    generation: u64,
    snapshots: Vec<Snapshot>,
    /// The snapshot each pin keeps (see [`Self::pin_view`]), out of the
    /// cache's turnover.
    pins: Vec<Option<usize>>,
    stamp: u64,
    last_tick: Option<u64>,
    scratch: Vec<usize>,
}

/// A summary: the settings that matter most, and how much the world holds.
impl<L> core::fmt::Debug for Smokes<L> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let pending = self
            .clouds
            .iter()
            .filter(|c| matches!(c.fill, Fill::Pending(_)))
            .count();
        f.debug_struct("Smokes")
            .field("units", &self.config.units)
            .field("tick_rate", &self.config.tick_rate)
            .field("clouds", &self.clouds.len())
            .field("pending_fills", &pending)
            .field("holes", &self.holes.len())
            .field("last_tick", &self.last_tick)
            .finish_non_exhaustive()
    }
}

impl<L: Level> Smokes<L> {
    /// An empty world: no clouds yet, smoke spreading around `level`.
    ///
    /// # Panics
    ///
    /// If [`Config::validate`] refuses `config`.
    pub fn new(config: Config, level: L) -> Self {
        if let Err(e) = config.validate() {
            panic!("Smokes::new: {e}");
        }
        let internal = config.tuning.to_internal(&config.units);
        Self {
            config,
            internal,
            level,
            clouds: Vec::new(),
            holes: Vec::new(),
            winds: Vec::new(),
            next_id: 0,
            generation: 0,
            snapshots: Vec::new(),
            pins: Vec::new(),
            stamp: 0,
            last_tick: None,
            scratch: Vec::new(),
        }
    }

    /// The configuration it was made with.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The caller's units ([`Config::units`]).
    pub fn units(&self) -> &Units {
        &self.config.units
    }

    /// The tuning in metres, with the grid rounded as it is used.
    #[doc(hidden)]
    pub fn internal_tuning(&self) -> &Tuning {
        &self.internal
    }

    /// The level smoke spreads around.
    pub fn level(&self) -> &L {
        &self.level
    }

    /// Replace the level. Clouds already filled keep their shape, and
    /// explosions what they were found to reach; fills in progress start over
    /// against the new level. Clouds that grow with the wind go by it a second
    /// or two later, with their next fill: they go through a door that has
    /// opened, and no further through one that has shut.
    pub fn set_level(&mut self, level: L) {
        self.level = level;
        for i in 0..self.clouds.len() {
            if matches!(self.clouds[i].fill, Fill::Pending(_)) {
                let spec = self.fill_spec(&self.clouds[i].spec);
                self.clouds[i].fill = Fill::Pending(Box::new(FillJob::new(spec)));
            }
            if let Some(downwind) = &mut self.clouds[i].downwind {
                downwind.level_changed();
            }
        }
    }

    fn rate(&self) -> f32 {
        self.config.tick_rate
    }

    fn fill_spec(&self, spec: &CloudSpec) -> FillSpec {
        make_fill_spec(&self.internal, self.config.tuning.voxel_size, &self.config.units, spec)
    }

    /// First tick from `pop` at which `pred(age)` holds, near `seconds` after
    /// it (`pred` must be monotonic in age). The last tick there is, if that's
    /// centuries off.
    fn first_tick(&self, pop: u64, seconds: f32, pred: impl Fn(f32) -> bool) -> u64 {
        let rate = self.rate();
        // The longer, the more coarsely an age is rounded, and the more ticks
        // there'd be to go through below.
        if seconds * rate >= (1u64 << 40) as f32 {
            return u64::MAX;
        }
        let age = |k: u64| k as f32 / rate;
        // The estimate is off by at most a tick or two of rounding.
        let mut k = (seconds.max(0.0) * rate).ceil() as u64;
        while k > 0 && pred(age(k - 1)) {
            k -= 1;
        }
        for _ in 0..4 {
            if pred(age(k)) {
                break;
            }
            k += 1;
        }
        pop.saturating_add(k)
    }

    /// The timeline a cloud of `spec` runs on.
    fn timeline_of(&self, spec: &CloudSpec) -> Timeline {
        spec.timeline.unwrap_or(self.config.tuning.timeline)
    }

    fn new_cloud(&mut self, spec: CloudSpec, fill: Fill) -> CloudId {
        let id = CloudId(self.next_id);
        self.next_id += 1;
        let timeline = self.timeline_of(&spec);
        let start_tick = self.first_tick(spec.pop_tick, timeline.start, |a| timeline.has_started(a));
        let end_tick = self.first_tick(spec.pop_tick, timeline.lifetime, |a| timeline.is_finished(a));
        let downwind = spec.grows().map(|growth| {
            let mut downwind = Downwind::new(self.fill_spec(&spec), growth, start_tick, self.rate());
            if let Fill::Ready(ready) = &fill {
                downwind.begin(ready.filled.shape.clone());
            }
            Box::new(downwind)
        });
        self.clouds.push(Cloud {
            id,
            spec,
            timeline,
            start_tick,
            end_tick,
            fill,
            downwind,
        });
        self.generation += 1;
        id
    }

    /// A grenade popped. Its fill runs a little every [`Self::advance`] and
    /// is finished on the spot if it is needed earlier.
    pub fn pop(&mut self, spec: CloudSpec) -> CloudId {
        let job = FillJob::new(self.fill_spec(&spec));
        self.new_cloud(spec, Fill::Pending(Box::new(job)))
    }

    /// A cloud whose fill was computed elsewhere (by [`fill_cloud`] on
    /// another thread, say). It must come from the same spec, level and
    /// tuning, or machines will disagree.
    ///
    /// A [`CloudShape`]'s contents are not part of the API, and it has no
    /// wire format: sending one between machines means sending its hidden
    /// fields, with the same version of this crate at both ends. Sending the
    /// [`CloudSpec`] is simpler. A shape's grid is used as it is. One put
    /// together by hand (received field by field, say) needs its bricks
    /// (`Grid::build_bricks`), and checks are
    /// faster with its front bounds and, if it is volumetric, its sample
    /// cells (`Grid::build_front_bounds`, `Grid::build_sample_cells`);
    /// without those they give the same answers. [`fill_cloud`] builds all
    /// three.
    pub fn insert(&mut self, spec: CloudSpec, shape: Arc<CloudShape>) -> CloudId {
        let ready = Ready::new(shape, spec, self.timeline_of(&spec));
        self.new_cloud(spec, Fill::Ready(ready))
    }

    /// Remove a cloud now, whatever its age.
    pub fn remove(&mut self, id: CloudId) -> bool {
        let before = self.clouds.len();
        self.clouds.retain(|c| c.id != id);
        let removed = self.clouds.len() != before;
        if removed {
            self.generation += 1;
        }
        removed
    }

    /// Remove every cloud and hole. The wind goes on blowing as it was last
    /// told to, from tick 0 on: so the ticks may start again.
    pub fn clear(&mut self) {
        self.clouds.clear();
        self.holes.clear();
        self.winds.drain(..self.winds.len().saturating_sub(1));
        for (tick, _) in &mut self.winds {
            *tick = 0;
        }
        self.generation += 1;
    }

    /// From `tick` on the wind over open ground is `wind`, in the caller's units
    /// a second. Until the first of these the air is still.
    ///
    /// It matters to clouds with a [`CloudSpec::wind_growth`]: they grow
    /// downwind, wherever [`Level::air`] says the wind gets to. Every machine has
    /// to be told, as it has of a pop or a shot; when and in what order makes no
    /// difference. It costs next to nothing, so a gusty wind may change every
    /// tick, but clouds look at it once a second. What a change does to them
    /// shows one to two seconds later.
    ///
    /// ```
    /// use smokescreen::glam::Vec3;
    /// use smokescreen::*;
    ///
    /// let mut smokes = Smokes::new(Config::new(Units::METRES_Y_UP, 128.0), FlatGround::default());
    /// smokes.wind(Vec3::new(4.5, 0.0, 0.0), 0); // a breeze along x
    /// smokes.pop(CloudSpec::new(Vec3::ZERO, 0, 7, Style::Volumetric).with_wind_growth(WindGrowth::default()));
    ///
    /// // A line of sight that crosses the wind's way 7 m downwind of the grenade.
    /// let (eye, target) = (Vec3::new(7.0, 1.5, -10.0), Vec3::new(7.0, 1.5, 10.0));
    /// assert!(!smokes.blocks_sight(eye, target, 2 * 128));
    /// assert!(smokes.blocks_sight(eye, target, 8 * 128));
    /// ```
    pub fn wind(&mut self, wind: Vec3, tick: u64) {
        let key = |(t, w): (u64, Vec3)| (t, w.x.to_bits(), w.y.to_bits(), w.z.to_bits());
        let Err(at) = self.winds.binary_search_by_key(&key((tick, wind)), |w| key(*w)) else {
            return; // heard before
        };
        self.winds.insert(at, (tick, wind));
        for cloud in &mut self.clouds {
            let Some(downwind) = &mut cloud.downwind else {
                continue;
            };
            downwind.wind_changed(tick);
            // Explosions from then on went off in other air, near a cloud that
            // was elsewhere.
            for h in self.holes.iter_mut().filter(|h| h.tick >= tick) {
                h.reaches.retain(|r| r.cloud != cloud.id);
            }
        }
        self.generation += 1;
    }

    /// The winds the world keeps, with the tick each came up at, exactly as they
    /// were given: those that any of its clouds grew in, and the one that's
    /// blowing. They come in order of tick. A late joiner needs them, with the
    /// clouds and [`Self::impacts`].
    pub fn winds(&self) -> impl Iterator<Item = (Vec3, u64)> + '_ {
        self.winds.iter().map(|&(tick, wind)| (wind, tick))
    }

    /// A shot from `start` to `end` at `tick`: a tunnel through any cloud it
    /// crosses. Ignored when holes are off.
    pub fn bullet(&mut self, start: Vec3, end: Vec3, tick: u64) {
        self.impact(Impact::Bullet { start, end, tick });
    }

    /// An explosion at `tick`: clears a sphere (default radius from the
    /// tuning) that refills. Walls don't stop it unless
    /// [`HoleSettings::explosion_through_walls`] is off. Ignored when holes
    /// are off.
    pub fn explosion(&mut self, center: Vec3, radius: Option<f32>, tick: u64) {
        self.impact(Impact::Explosion { center, radius, tick });
    }

    /// [`Self::explosion`] with a crisp edge, opening right behind the
    /// shockwave: see [`Impact::CrispExplosion`]. Ignored when holes are off.
    pub fn crisp_explosion(&mut self, center: Vec3, radius: Option<f32>, tick: u64) {
        self.impact(Impact::CrispExplosion { center, radius, tick });
    }

    /// A bullet or an explosion: what [`Self::bullet`], [`Self::explosion`]
    /// or [`Self::crisp_explosion`] does with its fields. Ignored when holes
    /// are off. For catching up from [`Self::impacts`], whatever kinds of
    /// impact a later version adds.
    pub fn impact(&mut self, impact: Impact) {
        let units = self.config.units;
        let Some(holes) = self.internal.holes else {
            return;
        };
        let kind = match impact {
            Impact::Bullet { start, end, .. } => HoleKind::Bullet {
                start: units.to_internal(start),
                end: units.to_internal(end),
            },
            Impact::Explosion { center, radius, .. } | Impact::CrispExplosion { center, radius, .. } => {
                HoleKind::Explosion {
                    center: units.to_internal(center),
                    radius: radius.map_or(holes.explosion_radius, |r| units.length_to_internal(r)),
                    crisp: matches!(impact, Impact::CrispExplosion { .. }),
                }
            }
        };
        let entry = HoleEntry {
            tick: impact.tick(),
            key: hole_key(&kind),
            kind,
            given: impact,
            reaches: Vec::new(),
        };
        let at = self
            .holes
            .partition_point(|h| (h.tick, h.key) <= (entry.tick, entry.key));
        self.holes.insert(at, entry);
        self.generation += 1;
    }

    /// Every bullet and explosion the world keeps, exactly as it was given
    /// (in your units, to the bit): those whose holes are open or still to
    /// come, and those that closed less than [`Config::history_ticks`] ago,
    /// whether or not they hit a cloud. They come in order of tick, and in
    /// the same order within a tick on every machine, whatever order they
    /// arrived in. Empty when holes are off, as impacts are then ignored.
    ///
    /// With the [`CloudSpec`] of each cloud still alive (and [`Self::winds`], if
    /// any grow with the wind), this is all a late joiner needs: its world then
    /// computes the same clouds, to the bit.
    /// The world keeps the impacts as given because it works in metres
    /// inside, and converting back wouldn't always give the same bits.
    ///
    /// ```
    /// use smokescreen::glam::Vec3;
    /// use smokescreen::*;
    ///
    /// let config = Config::new(Units::INCHES_Z_UP, 64.0);
    /// let ground = FlatGround::new(0.0, UpAxis::Z);
    /// let mut server = Smokes::new(config.clone(), ground);
    /// server.pop(CloudSpec::new(Vec3::ZERO, 0, 7, Style::Volumetric));
    /// let tick = 128;
    /// server.bullet(Vec3::new(-400.0, 0.0, 40.0), Vec3::new(400.0, 10.0, 50.0), tick - 4);
    /// server.advance(tick);
    ///
    /// // A player joins: send the clouds still alive and the impacts.
    /// let specs: Vec<CloudSpec> = server.clouds().filter(|c| c.end_tick() > tick).map(|c| *c.spec()).collect();
    /// let impacts: Vec<Impact> = server.impacts().collect();
    ///
    /// let mut client = Smokes::new(config, ground);
    /// for spec in specs {
    ///     client.pop(spec);
    /// }
    /// for impact in impacts {
    ///     client.impact(impact);
    /// }
    /// let (eye, enemy) = (Vec3::new(-400.0, 20.0, 45.0), Vec3::new(400.0, 0.0, 45.0));
    /// assert_eq!(client.occlusion(eye, enemy, tick).to_bits(), server.occlusion(eye, enemy, tick).to_bits());
    /// ```
    pub fn impacts(&self) -> impl Iterator<Item = Impact> + '_ {
        self.holes.iter().map(|h| h.given)
    }

    fn finish_fill(&mut self, i: usize) {
        if let Fill::Pending(job) = &mut self.clouds[i].fill {
            job.step(&self.level, &self.config.units, &mut Work::unlimited());
        }
        self.complete(i);
    }

    /// Turn a finished job into a ready cloud.
    fn complete(&mut self, i: usize) {
        let cloud = &mut self.clouds[i];
        let Fill::Pending(job) = &mut cloud.fill else {
            return;
        };
        if !job.is_done() {
            return;
        }
        let job = std::mem::replace(job, Box::new(FillJob::new(placeholder_spec())));
        let shape = Arc::new(job.into_shape());
        if let Some(downwind) = &mut cloud.downwind {
            downwind.begin(shape.clone());
        }
        cloud.fill = Fill::Ready(Ready::new(shape, cloud.spec, cloud.timeline));
    }

    /// Finish every fill whose cloud has started growing by `tick`.
    fn finish_due(&mut self, tick: u64) {
        for i in 0..self.clouds.len() {
            if tick >= self.clouds[i].start_tick && matches!(self.clouds[i].fill, Fill::Pending(_)) {
                self.finish_fill(i);
            }
        }
    }

    /// Call once per tick (calling again for the same tick is harmless).
    /// Spends the fill budget, finishes fills that are due, and forgets
    /// clouds and holes that ended more than [`Config::history_ticks`] ago.
    pub fn advance(&mut self, tick: u64) {
        // 0 when the same tick comes again: nothing more to spend.
        let elapsed = self.last_tick.map_or(1, |last| tick.saturating_sub(last)).min(8) as i64;
        self.last_tick = Some(self.last_tick.map_or(tick, |last| last.max(tick)));
        self.finish_due(tick);
        self.grow_on(tick, elapsed);

        // Earliest deadline first. The budget grows if a fill would otherwise
        // still be running when its cloud starts, spreading what is left
        // evenly over the ticks until then.
        let query = self.config.level_query_units as i64;
        let mut pending = std::mem::take(&mut self.scratch);
        pending.clear();
        pending.extend((0..self.clouds.len()).filter(|&i| matches!(self.clouds[i].fill, Fill::Pending(_))));
        pending.sort_by_key(|&i| (self.clouds[i].start_tick, self.clouds[i].id));
        let mut budget = self.config.fill_budget as i64 * elapsed;
        let mut due = 0;
        for &i in &pending {
            if let Fill::Pending(job) = &self.clouds[i].fill {
                due += job.remaining(query);
                let ticks = self.clouds[i].start_tick.saturating_sub(tick).max(1) as i64;
                budget = budget.max(due * elapsed / ticks);
            }
        }
        let mut work = Work::new(budget, query);
        for &i in &pending {
            if work.left() <= 0 {
                break;
            }
            if let Fill::Pending(job) = &mut self.clouds[i].fill
                && job.step(&self.level, &self.config.units, &mut work)
            {
                self.complete(i);
            }
        }
        self.scratch = pending;

        // Forget what can no longer matter.
        let history = self.config.history_ticks;
        let before = self.clouds.len();
        self.clouds.retain(|c| tick < c.end_tick.saturating_add(history));
        if self.clouds.len() != before {
            self.generation += 1;
        }
        // Of the winds: those before the one the oldest cloud popped in.
        let oldest = self.clouds.iter().map(|c| c.spec.pop_tick);
        let oldest = oldest.fold(tick.saturating_sub(history), u64::min);
        let blown = self.winds.partition_point(|(t, _)| *t <= oldest);
        self.winds.drain(..blown.saturating_sub(1));
        if let Some(h) = self.internal.holes {
            let lasting = (h.max_duration() * self.config.tick_rate).ceil() as u64 + 1;
            self.holes
                .retain(|e| tick < e.tick.saturating_add(lasting).saturating_add(history));
        }
    }

    /// Work on the next fills of the clouds that grow with the wind: what's left
    /// of each, spread over the ticks until it's needed.
    fn grow_on(&mut self, tick: u64, elapsed: i64) {
        let query = self.config.level_query_units as i64;
        let oldest = tick.saturating_sub(self.config.history_ticks);
        let around = Around {
            level: &self.level,
            units: &self.config.units,
            winds: &self.winds,
        };
        for cloud in &mut self.clouds {
            let Some(downwind) = &mut cloud.downwind else {
                continue;
            };
            if let Some((n, due)) = downwind.next(tick, cloud.end_tick) {
                let ticks = due.saturating_sub(tick).max(1) as i64;
                let units = downwind.remaining(n, query).max(1000 * ticks) * elapsed / ticks;
                downwind.work(n, around, &mut Work::new(units, query));
            }
            downwind.forget(oldest);
        }
    }

    /// Clouds whose fill is still running.
    pub fn pending_fills(&self) -> usize {
        self.clouds
            .iter()
            .filter(|c| matches!(c.fill, Fill::Pending(_)))
            .count()
    }

    /// Every cloud, in the order they were added.
    pub fn clouds(&self) -> impl Iterator<Item = CloudInfo<'_>> {
        self.clouds.iter().map(CloudInfo::new)
    }

    /// The cloud with this handle, if the world still has it.
    pub fn cloud(&self, id: CloudId) -> Option<CloudInfo<'_>> {
        self.clouds.iter().find(|c| c.id == id).map(CloudInfo::new)
    }

    /// Find out which clouds the explosions open at `tick` clear, where that's
    /// not just those they're near: with
    /// [`HoleSettings::explosion_through_walls`] off, one needs a straight line
    /// to a cloud. And in a cloud that grows with the wind it clears the smoke
    /// that was there when it went off, not what gets there later. Each is asked
    /// once about each cloud, and the answer kept: neither changes it later.
    fn find_reaches(&mut self, tick: u64) {
        let Some(settings) = self.internal.holes else {
            return;
        };
        let through = settings.explosion_through_walls;
        let asks = |cloud: &Cloud| !through || cloud.downwind.is_some();
        if !self.clouds.iter().any(asks) {
            return;
        }
        let rate = self.config.tick_rate;
        let around = Around {
            level: &self.level,
            units: &self.config.units,
            winds: &self.winds,
        };
        for h in self.holes.iter_mut().take_while(|h| h.tick <= tick) {
            let HoleKind::Explosion { center, radius, .. } = h.kind else {
                continue;
            };
            if h.kind.shape((tick - h.tick) as f32 / rate, &settings).is_none() {
                continue;
            }
            for cloud in self.clouds.iter_mut().filter(|c| asks(c)) {
                let Fill::Ready(ready) = &cloud.fill else {
                    continue;
                };
                if h.tick < cloud.spec.pop_tick
                    || ready.filled.shape.is_empty()
                    || h.reaches.iter().any(|r| r.cloud == cloud.id)
                {
                    continue;
                }
                // As it was when the explosion went off.
                let then = cloud.downwind.as_mut().map(|d| d.between(h.tick, around).shape());
                let (shape, bounds) = match &then {
                    Some(shape) => (shape, shape.bounds()),
                    None => (&ready.filled.shape, ready.bounds),
                };
                let clears = boxes_overlap(h.kind.bounds(&settings), bounds)
                    && (through
                        || reaches(
                            &self.level,
                            &self.config.units,
                            self.config.tuning.voxel_size,
                            &shape.grid,
                            center,
                            radius,
                        ));
                let taken = match &cloud.downwind {
                    Some(downwind) if clears => downwind.taken(center, h.tick, around),
                    _ => Vec3::ZERO,
                };
                h.reaches.push(Reach {
                    cloud: cloud.id,
                    clears,
                    taken,
                });
            }
        }
    }

    /// Compute (or reuse) the state of every cloud at `tick`, finishing any
    /// fill needed for it. Returns the snapshot's index.
    fn prepare(&mut self, tick: u64) -> usize {
        self.stamp += 1;
        if let Some(i) = self
            .snapshots
            .iter()
            .position(|s| s.tick == tick && s.generation == self.generation)
        {
            self.snapshots[i].stamp = self.stamp;
            return i;
        }
        self.finish_due(tick);
        self.find_reaches(tick);
        // Pinned snapshots stay out of the turnover, and don't take the
        // cache's room.
        let pinned = |i: usize| self.pins.contains(&Some(i));
        let held = (0..self.snapshots.len()).filter(|&i| pinned(i)).count();
        let slot = if self.snapshots.len() < self.config.cached_ticks.max(1) + held {
            self.snapshots.push(Snapshot {
                tick,
                generation: 0,
                stamp: 0,
                len: 0,
                states: Vec::new(),
                uncounted: 0,
                facets_to_bound: false,
                broad: BroadPhase::default(),
            });
            self.snapshots.len() - 1
        } else {
            (0..self.snapshots.len())
                .filter(|&i| !pinned(i))
                .min_by_key(|&i| self.snapshots[i].stamp)
                .unwrap_or(0)
        };
        let rate = self.config.tick_rate;
        let max_clouds = self.internal.max_clouds;
        let around = Around {
            level: &self.level,
            units: &self.config.units,
            winds: &self.winds,
        };
        let snap = &mut self.snapshots[slot];
        snap.tick = tick;
        snap.generation = self.generation;
        snap.stamp = self.stamp;
        snap.len = 0;
        for cloud in &mut self.clouds {
            let Some(age) = cloud.age(tick, rate) else {
                continue;
            };
            let Fill::Ready(ready) = &cloud.fill else {
                continue;
            };
            let tl = &cloud.timeline;
            if !tl.has_started(age) || tl.is_finished(age) || ready.filled.shape.is_empty() {
                continue;
            }
            // Where it has got to by now, if it grows with the wind.
            let between = cloud.downwind.as_mut().map(|d| d.between(tick, around));
            let filled = match &between {
                Some(now) if !now.is(&ready.filled.shape) => &Arc::new(Filled {
                    shape: now.shape(),
                    spec: cloud.spec,
                    timeline: cloud.timeline,
                }),
                _ => &ready.filled,
            };
            let shape = &filled.shape;
            if shape.is_empty() {
                continue;
            }
            let bounds = if between.is_some() {
                shape.bounds()
            } else {
                ready.bounds
            };
            if snap.len == snap.states.len() {
                snap.states.push(CloudState::default());
            }
            let st = &mut snap.states[snap.len];
            snap.len += 1;
            st.id = cloud.id;
            // Kept as it is while the slot's state is the same cloud's (a
            // grown cloud's, every tick).
            if !st.filled.as_ref().is_some_and(|f| Arc::ptr_eq(f, filled)) {
                st.filled = Some(filled.clone());
            }
            st.age = age;
            st.growth = tl.growth(age);
            st.dissolve = tl.dissolve(age);
            // Kept from this slot's last tick while growth and dissolve are
            // the same (a grown cloud's, every tick).
            if shape.facets.is_none() {
                st.density.set(st.growth, st.dissolve);
            } else {
                st.density.set(0.0, 0.0);
            }
            st.bounds = bounds;
            st.gone = match &mut cloud.downwind {
                Some(downwind) => downwind.gone(tick, around),
                None => Vec3::ZERO,
            };
            st.between = between;
            st.holes.clear();
            if let Some(hs) = &self.internal.holes {
                collect_holes(
                    &self.holes,
                    cloud.id,
                    cloud.spec.pop_tick,
                    tick,
                    rate,
                    hs,
                    bounds,
                    self.internal.max_holes_per_cloud,
                    &mut st.holes,
                );
            }
            st.live.clear();
            if let Some(f) = &shape.facets {
                st.live.extend(
                    f.puffs
                        .iter()
                        .zip(&ready.arrival)
                        .map(|(p, t_in)| p.live(*t_in, age, tl, &f.settings)),
                );
                if cloud.spec.style == Style::Crystal {
                    shrink_for_holes(&mut st.live, &st.holes);
                }
            }
            st.active = active_bounds(shape, st);
        }
        // The same order on every machine, whatever order the pops arrived
        // in (sums over clouds depend on it), and the newest `max_clouds`.
        let states = &mut snap.states[..snap.len];
        states.sort_unstable_by_key(|st| {
            // Every state filled in here has its cloud's.
            let key = st.filled.as_ref().map(|f| {
                let o = f.spec.origin;
                (
                    f.spec.pop_tick,
                    f.spec.seed,
                    o.x.to_bits(),
                    o.y.to_bits(),
                    o.z.to_bits(),
                    f.spec.style as u8,
                    f.spec.grows().map(|g| [g.share, g.ahead, g.stays].map(f32::to_bits)),
                )
            });
            (key, st.id)
        });
        snap.uncounted = snap.len.saturating_sub(max_clouds);
        if snap.len > max_clouds {
            states.rotate_left(snap.len - max_clouds);
            snap.len = max_clouds;
        }
        // States past the end keep their buffers for later ticks, but not
        // the fills of clouds that may be gone.
        for st in &mut snap.states[snap.len..] {
            st.filled = None;
            st.between = None;
        }
        snap.facets_to_bound = snap.states[..snap.len]
            .iter()
            .any(|st| st.dissolve <= LATE_FADE && st.filled.as_ref().is_some_and(|f| f.spec.style == Style::Faceted));
        snap.broad.build(&snap.states[..snap.len]);
        slot
    }

    /// Every cloud at `tick`, for many queries (from many threads) or for
    /// drawing. Computing a tick's state costs about 20 ns per faceted puff;
    /// it is cached for the last few ticks asked for.
    pub fn view(&mut self, tick: u64) -> View<'_> {
        let slot = self.prepare(tick);
        self.view_of(slot)
    }

    fn view_of(&self, slot: usize) -> View<'_> {
        let snap = &self.snapshots[slot];
        View {
            tick: snap.tick,
            states: &snap.states[..snap.len],
            uncounted: snap.uncounted,
            config: &self.config,
            facets_to_bound: snap.facets_to_bound,
            broad: &snap.broad,
        }
    }

    /// Prepares the view of `tick` and keeps it under `pin` (a small
    /// number) until `pin` is pinned again, as the world is now: later pops,
    /// holes and removals don't change it, and other ticks' views don't push
    /// it out of the cache. For `bevy_smokescreen`'s read-only queries.
    #[doc(hidden)]
    pub fn pin_view(&mut self, pin: usize, tick: u64) {
        let slot = self.prepare(tick);
        if self.pins.len() <= pin {
            self.pins.resize(pin + 1, None);
        }
        self.pins[pin] = Some(slot);
    }

    /// The view `pin` keeps (see [`Self::pin_view`]), if it has been pinned.
    #[doc(hidden)]
    pub fn pinned_view(&self, pin: usize) -> Option<View<'_>> {
        let slot = (*self.pins.get(pin)?)?;
        Some(self.view_of(slot))
    }

    /// The amount of cloud along the segment `from..to` at `tick`, every
    /// cloud added up, in the caller's units (see [`Style`]).
    pub fn occlusion(&mut self, from: Vec3, to: Vec3, tick: u64) -> f32 {
        self.view(tick).occlusion(from, to)
    }

    /// Does the segment `from..to` pass through at least
    /// [`Tuning::sight_threshold`] of cloud at `tick`? The answer
    /// `occlusion > 0 && occlusion >= threshold` gives, but it stops
    /// counting early. Through faceted clouds under [`FacetRule::Exact`] it
    /// decides most lines from exact bounds on the amount instead of the
    /// sphere trace: the puffs' hard polyhedra lie inside the cloud, and the
    /// polyhedra grown by the blend radius contain it. Only lines within
    /// 2 cm of the threshold are traced. The trace places each surface
    /// crossing to about 5 mm, so the two could only differ on a line that
    /// crosses the surface many times; none did in 730,000 random lines.
    pub fn blocks_sight(&mut self, from: Vec3, to: Vec3, tick: u64) -> bool {
        self.view(tick).blocks_sight(from, to)
    }

    /// Density (0..1 per cloud, summed) at a point at `tick`: a volumetric
    /// cloud's density, and 1 inside a faceted or crystal cloud, 0 outside.
    /// [`Self::density_of`] gives one cloud's.
    pub fn density_at(&mut self, p: Vec3, tick: u64) -> f32 {
        self.view(tick).density_at(p)
    }

    /// One cloud's density (0..1) at a point at `tick`: what
    /// [`Self::density_at`] adds for it, to the bit, so that gas can hurt
    /// where plain smoke doesn't. 0 where it adds nothing: outside the
    /// cloud, before it starts or once it is gone, past
    /// [`Tuning::max_clouds`], and for a handle the world doesn't have.
    /// Added up over every cloud, the densities give `density_at`: to the
    /// bit where at most two clouds hold the point, and to within rounding
    /// where more do (the order of adding counts then).
    pub fn density_of(&mut self, cloud: CloudId, p: Vec3, tick: u64) -> f32 {
        self.view(tick).density_of(cloud, p)
    }
}

/// Crystal puffs shrink out of the way of holes: each keeps its corners
/// clear of every open hole's core, so a shot opens a clean tunnel through
/// the crystals. The core is as wide as the faceted style's hole:
/// `radius × min(1, 1.5 × strength)` around a bullet's path, 0.8 of that
/// around a blast.
fn shrink_for_holes(live: &mut [LivePuff], holes: &[HoleShape]) {
    for h in holes {
        let blast = if h.a == h.b { 0.8 } else { 1.0 };
        let clear = h.radius * (h.strength * 1.5).min(1.0) * blast;
        if clear <= 0.0 {
            continue;
        }
        for p in live.iter_mut() {
            if p.radius <= 0.0 {
                continue;
            }
            let reach = p.radius * p.ratio;
            let d = distance_to_segment(p.center, h.a, h.b);
            if d < clear + reach {
                p.radius *= (d - clear).max(0.0) / reach;
                p.core = p.core.min(p.radius);
            }
        }
    }
}

/// What a cloud occupies at one tick (see [`CloudState::active`]).
fn active_bounds(shape: &CloudShape, state: &CloudState) -> Option<(Vec3, Vec3)> {
    match &shape.facets {
        Some(f) => {
            let mut bounds: Option<(Vec3, Vec3)> = None;
            for p in &state.live {
                if p.radius <= 0.0 {
                    continue;
                }
                let r = Vec3::splat(p.radius * p.ratio + f.settings.blend);
                let (lo, hi) = (p.center - r, p.center + r);
                bounds = Some(bounds.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
            }
            bounds
        }
        None => {
            let grid = &shape.grid;
            if grid.front_bounds.is_empty() {
                return Some(state.bounds);
            }
            // As in `VolumeField::amount`: no density from this byte on.
            let skip_from = state.density.empty_from() as usize;
            if skip_from == 0 {
                return None;
            }
            grid.front_bounds[skip_from - 1]
        }
    }
}

/// Faceted: seconds after the pop when each puff pops in.
fn arrival_times(shape: &CloudShape, timeline: &Timeline) -> Vec<f32> {
    shape
        .facets
        .as_ref()
        .map(|f| f.puffs.iter().map(|p| p.arrival_time(timeline)).collect())
        .unwrap_or_default()
}

fn placeholder_spec() -> FillSpec {
    FillSpec {
        origin: Vec3::ZERO,
        source: Source::Point,
        from: Arc::new([]),
        aligned: false,
        drawn: None,
        crystal: false,
        dims: UVec3::splat(4),
        voxel: 1.0,
        level_voxel: 1.0,
        volume: 0.0,
        up_cost: 1.0,
        down_cost: 1.0,
        lumpiness: 0.0,
        lump_size: 1.0,
        floor_fraction: 0.0,
        seed: 0,
        facets: None,
    }
}

/// The newest `max` open holes from events between a cloud's pop and `tick`
/// that overlap `bounds`, oldest first; without the explosions that walls
/// shield it from.
#[allow(clippy::too_many_arguments)]
fn collect_holes(
    holes: &[HoleEntry],
    cloud: CloudId,
    pop_tick: u64,
    tick: u64,
    rate: f32,
    settings: &HoleSettings,
    bounds: (Vec3, Vec3),
    max: usize,
    out: &mut Vec<HoleShape>,
) {
    let end = holes.partition_point(|h| h.tick <= tick);
    for h in holes[..end].iter().rev() {
        if out.len() >= max || h.tick < pop_tick {
            break;
        }
        let age = (tick - h.tick) as f32 / rate;
        let Some(mut shape) = h.kind.shape(age, settings) else {
            continue;
        };
        if !boxes_overlap(h.kind.bounds(settings), bounds) {
            continue;
        }
        if let Some(reach) = h.reaches.iter().find(|r| r.cloud == cloud) {
            if !reach.clears {
                continue;
            }
            // The wind closes it from one side.
            let gone = hole_gone(&h.kind, age, reach.taken, settings);
            shape.a += gone;
            shape.b += gone;
        }
        if let HoleKind::Bullet { start, end } = h.kind {
            // Clip the tunnel to the cloud; inside it nothing changes.
            let pad = Vec3::splat(settings.bullet_radius);
            let Some((t0, t1)) = clip_segment(start, end, bounds.0 - pad, bounds.1 + pad) else {
                continue;
            };
            shape.a = start.lerp(end, t0);
            shape.b = start.lerp(end, t1);
        }
        out.push(shape);
    }
    out.reverse();
}

/// Run a whole fill at once, outside any world: on a worker thread, say, for
/// [`Smokes::insert`]. Same result as [`Smokes::pop`] gives.
///
/// A [`CloudShape`] has no wire format. To share a cloud between machines,
/// send its [`CloudSpec`]: every machine fills the same cloud from it.
///
/// # Panics
///
/// If [`Config::validate`] refuses `config`.
pub fn fill_cloud<L: Level + ?Sized>(config: &Config, spec: &CloudSpec, level: &L) -> CloudShape {
    if let Err(e) = config.validate() {
        panic!("fill_cloud: {e}");
    }
    let internal = config.tuning.to_internal(&config.units);
    crate::fill::fill_now(
        make_fill_spec(&internal, config.tuning.voxel_size, &config.units, spec),
        level,
        &config.units,
    )
}

/// A fill's parameters in metres, from tuning in metres (and the voxel size
/// in the caller's units, for asking the level).
pub(crate) fn make_fill_spec(t: &Tuning, level_voxel: f32, units: &Units, spec: &CloudSpec) -> FillSpec {
    let source = match spec.source {
        CloudSource::Point => Source::Point,
        CloudSource::Line { end } => Source::Line {
            end: units.to_internal(end),
        },
        CloudSource::Box { half_extents } => Source::Box {
            half: (units.dir_to_internal(half_extents) * units.metres_per_unit).abs(),
        },
    };
    let (facets, crystal) = match spec.style {
        Style::Volumetric => (None, false),
        Style::Faceted => (Some(t.facets), false),
        Style::Crystal => (
            Some(FacetSettings {
                blend: 0.0,
                ..t.crystals
            }),
            true,
        ),
    };
    let grows = spec.grows().is_some();
    FillSpec {
        origin: units.to_internal(spec.origin),
        source,
        from: Arc::new([]),
        aligned: grows,
        drawn: None,
        dims: if grows { t.wind_grid_dims } else { t.grid_dims },
        voxel: t.voxel_size,
        level_voxel,
        volume: spec.volume.map_or(t.volume, |v| units.volume_to_internal(v)),
        up_cost: t.up_cost,
        down_cost: t.down_cost,
        lumpiness: t.lumpiness,
        lump_size: t.lump_size,
        floor_fraction: t.floor_fraction,
        seed: spec.seed,
        facets,
        crystal,
    }
}

/// Slack (metres) the chord bounds keep from the sight threshold, so they
/// never contradict the sphere trace, which locates each surface crossing
/// to about [`crate::facets::MIN_STEP`]: a few crossings' worth.
const FACET_MARGIN: f32 = 0.02;

/// Dissolve past which faceted clouds are traced without trying the bounds.
const LATE_FADE: f32 = 0.7;

/// What the chord bounds settled (see `View::facet_bounds`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Blocked,
    Clear,
    Trace,
}

/// What a world knows about one cloud.
#[derive(Clone, Copy)]
pub struct CloudInfo<'a> {
    cloud: &'a Cloud,
}

/// Everything but the fill, which is megabytes of voxels: whether it is
/// done instead.
impl core::fmt::Debug for CloudInfo<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CloudInfo")
            .field("id", &self.cloud.id)
            .field("spec", &self.cloud.spec)
            .field("timeline", &self.cloud.timeline)
            .field("start_tick", &self.cloud.start_tick)
            .field("end_tick", &self.cloud.end_tick)
            .field("filled", &self.cloud.ready().is_some())
            .finish()
    }
}

impl<'a> CloudInfo<'a> {
    fn new(cloud: &'a Cloud) -> Self {
        Self { cloud }
    }

    /// Its handle.
    pub fn id(&self) -> CloudId {
        self.cloud.id
    }

    /// The spec it was added with.
    pub fn spec(&self) -> &'a CloudSpec {
        &self.cloud.spec
    }

    /// The timeline it runs on: its spec's, or else the tuning's.
    pub fn timeline(&self) -> &'a Timeline {
        &self.cloud.timeline
    }

    /// First tick at which the cloud has started to grow.
    pub fn start_tick(&self) -> u64 {
        self.cloud.start_tick
    }

    /// First tick at which it is gone.
    pub fn end_tick(&self) -> u64 {
        self.cloud.end_tick
    }

    /// The finished fill, once it is. Of a cloud that grows with the wind, the
    /// first one: what its grenade filled.
    pub fn shape(&self) -> Option<&'a Arc<CloudShape>> {
        self.cloud.ready().map(|r| &r.filled.shape)
    }

    /// Every fill it has of a cloud that grows with the wind, the next one too
    /// if it's done; of any other, its only one. For lighting them before they
    /// show.
    #[doc(hidden)]
    pub fn fills(&self) -> impl Iterator<Item = &'a Arc<CloudShape>> + use<'a> {
        let later = self.cloud.downwind.iter().flat_map(|d| d.fills().skip(1));
        self.shape().into_iter().chain(later)
    }

    /// Seconds since the pop at `tick` (`None` before the pop).
    pub fn age(&self, tick: u64, tick_rate: f32) -> Option<f32> {
        self.cloud.age(tick, tick_rate)
    }
}

/// Every cloud at one tick. Answers any number of queries without
/// allocating, from any number of threads.
#[derive(Clone, Copy)]
pub struct View<'a> {
    tick: u64,
    states: &'a [CloudState],
    uncounted: usize,
    config: &'a Config,
    facets_to_bound: bool,
    broad: &'a BroadPhase,
}

/// A summary: the tick, and how many clouds count at it.
impl core::fmt::Debug for View<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("View")
            .field("tick", &self.tick)
            .field("clouds", &self.states.len())
            .field("uncounted", &self.uncounted)
            .finish_non_exhaustive()
    }
}

/// One cloud at the view's tick.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct CloudView<'a> {
    pub state: &'a CloudState,
    pub shape: &'a Arc<CloudShape>,
    pub spec: &'a CloudSpec,
    pub timeline: &'a Timeline,
    volume_steps: VolumeSteps,
}

impl<'a> CloudView<'a> {
    /// The faceted cloud's distance field, if it is faceted.
    pub fn facet_field(&self) -> Option<FacetField<'a>> {
        let f = self
            .shape
            .facets
            .as_ref()
            .filter(|_| self.spec.style == Style::Faceted)?;
        Some(FacetField {
            grid: &self.shape.grid,
            bins: &f.bins,
            live: &self.state.live,
            blend: f.settings.blend,
            holes: &self.state.holes,
        })
    }

    /// The faceted cloud's cores (see [`FacetRule::Core`]), if it is faceted.
    pub(crate) fn core_field(&self) -> Option<CoreField<'a>> {
        let f = self
            .shape
            .facets
            .as_ref()
            .filter(|_| self.spec.style == Style::Faceted)?;
        Some(CoreField {
            bins: &f.bins,
            live: &self.state.live,
            holes: &self.state.holes,
        })
    }

    /// The faceted cloud's hard polyhedra (see [`FacetRule::Chords`]), if it
    /// is faceted.
    pub fn chord_field(&self) -> Option<ChordField<'a>> {
        let f = self
            .shape
            .facets
            .as_ref()
            .filter(|_| self.spec.style == Style::Faceted)?;
        Some(ChordField {
            bins: &f.bins,
            live: &self.state.live,
            puffs: &f.puffs,
            holes: &self.state.holes,
        })
    }

    /// The crystal cloud's puffs, if it is crystal.
    pub(crate) fn crystal_field(&self) -> Option<CrystalField<'a>> {
        let f = self
            .shape
            .facets
            .as_ref()
            .filter(|_| self.spec.style == Style::Crystal)?;
        Some(CrystalField {
            bins: &f.bins,
            live: &self.state.live,
        })
    }

    /// The volumetric cloud's density field, if it is volumetric.
    pub(crate) fn volume_field(&self) -> Option<VolumeField<'a>> {
        self.shape.facets.is_none().then_some(VolumeField {
            grid: &self.shape.grid,
            density: &self.state.density,
            holes: &self.state.holes,
            step: self.volume_steps.step(self.shape.grid.voxel_size),
        })
    }
}

impl<'a> View<'a> {
    /// The tick it shows.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// How many clouds present at this tick it leaves out, past
    /// [`Tuning::max_clouds`]: the oldest, which neither count nor are drawn.
    #[doc(hidden)]
    pub fn uncounted(&self) -> usize {
        self.uncounted
    }

    /// The clouds present at this tick (started and not yet gone).
    #[doc(hidden)]
    pub fn clouds(&self) -> impl Iterator<Item = CloudView<'a>> + 'a {
        let volume_steps = self.config.tuning.volume_steps;
        self.states.iter().filter_map(move |state| {
            let filled = state.filled.as_ref()?;
            Some(CloudView {
                state,
                shape: &filled.shape,
                spec: &filled.spec,
                timeline: &filled.timeline,
                volume_steps,
            })
        })
    }

    /// See [`Smokes::occlusion`].
    pub fn occlusion(&self, from: Vec3, to: Vec3) -> f32 {
        let mut acc = 0.0;
        self.integrate(from, to, &mut acc, &|_| false);
        self.config.units.length_from_internal(acc)
    }

    /// See [`Smokes::blocks_sight`].
    pub fn blocks_sight(&self, from: Vec3, to: Vec3) -> bool {
        // Faceted clouds under the exact rule: decide from chord bounds
        // where they settle it (see `facet_bounds`).
        if self.facets_to_bound && self.config.tuning.facet_rule == FacetRule::Exact {
            return self.blocks_sight_bounded(from, to);
        }
        let units = self.config.units;
        let threshold = self.config.tuning.sight_threshold;
        let mut acc = 0.0;
        self.integrate(from, to, &mut acc, &|acc| {
            let amount = units.length_from_internal(acc);
            amount > 0.0 && amount >= threshold
        })
    }

    /// [`Self::blocks_sight`] with faceted clouds under the exact rule: from
    /// the chord bounds where they settle it, tracing the segment only
    /// where they don't. Kept out of line so that the plain path above
    /// compiles as it did without it.
    #[inline(never)]
    fn blocks_sight_bounded(&self, from: Vec3, to: Vec3) -> bool {
        let units = self.config.units;
        let threshold = self.config.tuning.sight_threshold;
        let stop = |acc: f32| {
            let amount = units.length_from_internal(acc);
            amount > 0.0 && amount >= threshold
        };
        match self.facet_bounds(from, to, &stop) {
            Verdict::Blocked => true,
            Verdict::Clear => false,
            Verdict::Trace => {
                let mut acc = 0.0;
                self.integrate(from, to, &mut acc, &stop)
            }
        }
    }

    /// `blocks_sight` by bounds: every cloud's amount is at least its
    /// lower bound (crystal, core and volumetric clouds integrated as usual,
    /// faceted ones by [`ChordBounds`]) and at most its upper bound, so the
    /// segment is blocked once the lower bounds reach the threshold and
    /// clear if the upper bounds never do. The sphere trace locates each
    /// surface crossing to about [`crate::facets::MIN_STEP`]; a margin of
    /// [`FACET_MARGIN`] keeps the bounds on its side of the threshold, so a
    /// segment is only left to the trace when it is within that of blocked.
    fn facet_bounds(&self, from: Vec3, to: Vec3, stop: &dyn Fn(f32) -> bool) -> Verdict {
        let units = &self.config.units;
        let margin = FACET_MARGIN;
        let a = units.to_internal(from);
        let delta = units.to_internal(to) - a;
        let len = delta.length();
        if len.is_nan() || len <= 0.0 {
            return Verdict::Clear;
        }
        let rd = delta / len;
        let inv = safe_recip(rd);
        let (mut lower, mut upper) = (0.0f32, 0.0f32);
        let mut crossed = false;
        let mut buf = None;
        let end = units.to_internal(to);
        let candidates = self.broad.candidates(a.min(end) - BROAD_PAD, a.max(end) + BROAD_PAD);
        let settled = visit_candidates(self.states, candidates, |state| {
            let (lo, hi) = state.bounds;
            let (t0, t1) = slab(a, inv, lo, hi);
            let (t0, t1) = (t0.max(0.0), t1.min(len));
            if t1 <= t0 {
                return None;
            }
            let (alo, ahi) = state.active?;
            let (u0, u1) = slab(a, inv, alo, ahi);
            let (u0, u1) = (u0.max(t0), u1.min(t1));
            if u1 < u0 {
                return None;
            }
            let filled = state.filled.as_ref()?;
            let (shape, style) = (&filled.shape, filled.spec.style);
            crossed = true;
            // Faceted: chord bounds. Any other cloud: its exact amount,
            // which serves as both bounds.
            let mut part = 0.0;
            let stopped = match &shape.facets {
                Some(_) if style == Style::Faceted && state.dissolve > LATE_FADE => {
                    // Late in the fade the puffs left are small next to
                    // the blend radius, so the bounds seldom settle a line;
                    // the trace is cheap then anyway.
                    return Some(Verdict::Trace);
                }
                Some(f) if style == Style::Faceted => {
                    // Over the whole box, like the trace: a grown polyhedron
                    // can reach a little past what the puffs occupy.
                    let holes = holes_near(&state.holes, a, inv, t0, t1, |h| h.radius * 0.2, &mut buf);
                    let b = ChordBounds {
                        bins: &f.bins,
                        live: &state.live,
                        puffs: &f.puffs,
                        blend: f.settings.blend,
                        holes,
                    }
                    .amount_until(a, rd, t0, t1, &|l| stop(lower + l - margin));
                    upper += b.upper - b.lower;
                    part = b.lower;
                    stop(lower + part - margin)
                }
                Some(f) => CrystalField {
                    bins: &f.bins,
                    live: &state.live,
                }
                .amount(a, rd, u0, u1, &mut part, &|p| stop(lower + p - margin)),
                None => {
                    let holes = holes_near(&state.holes, a, inv, t0, t1, |_| 0.0, &mut buf);
                    VolumeField {
                        grid: &shape.grid,
                        density: &state.density,
                        holes,
                        step: self.config.tuning.volume_steps.step(shape.grid.voxel_size),
                    }
                    .amount(a, rd, t0, t1, &mut part, &|p| stop(lower + p - margin))
                }
            };
            lower += part;
            upper += part;
            stopped.then_some(Verdict::Blocked)
        });
        if let Some(verdict) = settled {
            return verdict;
        }
        // Nothing crossed, or the bounds settle it (with the margin: the
        // amounts of the other clouds were summed in a different order
        // from the trace's, which can differ in the last bit).
        if !crossed || !stop(upper + margin) {
            Verdict::Clear
        } else if stop(lower - margin) {
            Verdict::Blocked
        } else {
            Verdict::Trace
        }
    }

    /// See [`Smokes::density_at`].
    pub fn density_at(&self, p: Vec3) -> f32 {
        let p = self.config.units.to_internal(p);
        let mut sum = 0.0;
        let candidates = self.broad.candidates(p - BROAD_PAD, p + BROAD_PAD);
        visit_candidates(self.states, candidates, |state| {
            if let Some(term) = self.density_term(state, p) {
                sum += term;
            }
            None::<()>
        });
        sum
    }

    /// See [`Smokes::density_of`].
    pub fn density_of(&self, cloud: CloudId, p: Vec3) -> f32 {
        let p = self.config.units.to_internal(p);
        self.states
            .iter()
            .find(|state| state.id == cloud)
            .and_then(|state| self.density_term(state, p))
            .unwrap_or(0.0)
    }

    /// One cloud's term of [`Self::density_at`] at `p` (internal frame), or
    /// `None` where it adds nothing. [`Self::density_of`] gives the same, so
    /// the two agree to the bit.
    fn density_term(&self, state: &CloudState, p: Vec3) -> Option<f32> {
        let (lo, hi) = state.bounds;
        if p.cmplt(lo).any() || p.cmpgt(hi).any() {
            return None;
        }
        let filled = state.filled.as_ref()?;
        let cloud = CloudView {
            state,
            shape: &filled.shape,
            spec: &filled.spec,
            timeline: &filled.timeline,
            volume_steps: self.config.tuning.volume_steps,
        };
        let core_rule = self.config.tuning.facet_rule == FacetRule::Core;
        let chord_rule = self.config.tuning.facet_rule == FacetRule::Chords;
        let inside = |yes: bool| if yes { 1.0 } else { 0.0 };
        Some(if let Some(c) = cloud.crystal_field() {
            inside(c.inside(p))
        } else if let (true, Some(c)) = (core_rule, cloud.core_field()) {
            inside(c.inside(p))
        } else if let (true, Some(c)) = (chord_rule, cloud.chord_field()) {
            inside(c.inside(p))
        } else if let Some(f) = cloud.facet_field() {
            inside(f.sdf(p) < 0.0)
        } else if let Some(v) = cloud.volume_field() {
            v.density(p)
        } else {
            0.0
        })
    }

    fn integrate(&self, from: Vec3, to: Vec3, acc: &mut f32, stop: &dyn Fn(f32) -> bool) -> bool {
        let units = &self.config.units;
        let a = units.to_internal(from);
        let delta = units.to_internal(to) - a;
        let len = delta.length();
        if len.is_nan() || len <= 0.0 {
            return false;
        }
        let rd = delta / len;
        let inv = safe_recip(rd);
        let facet_rule = self.config.tuning.facet_rule;
        let mut buf = None;
        let end = units.to_internal(to);
        let candidates = self.broad.candidates(a.min(end) - BROAD_PAD, a.max(end) + BROAD_PAD);
        visit_candidates(self.states, candidates, |state| {
            // Broad phase: the cloud's box, then what it occupies now.
            let (lo, hi) = state.bounds;
            let (t0, t1) = slab(a, inv, lo, hi);
            let (t0, t1) = (t0.max(0.0), t1.min(len));
            if t1 <= t0 {
                return None;
            }
            let (alo, ahi) = state.active?;
            let (u0, u1) = slab(a, inv, alo, ahi);
            let (u0, u1) = (u0.max(t0), u1.min(t1));
            if u1 < u0 {
                return None;
            }
            let filled = state.filled.as_ref()?;
            let shape = &filled.shape;
            // Only the holes that could matter along this segment; the rest
            // would change nothing.
            let stopped = match &shape.facets {
                Some(f) if filled.spec.style == Style::Crystal => CrystalField {
                    bins: &f.bins,
                    live: &state.live,
                }
                .amount(a, rd, u0, u1, acc, stop),
                Some(f) if facet_rule == FacetRule::Core => {
                    let holes = holes_near(&state.holes, a, inv, u0, u1, |h| h.radius * 0.2, &mut buf);
                    CoreField {
                        bins: &f.bins,
                        live: &state.live,
                        holes,
                    }
                    .amount(a, rd, u0, u1, acc, stop)
                }
                Some(f) if facet_rule == FacetRule::Chords => {
                    let holes = holes_near(&state.holes, a, inv, u0, u1, |h| h.radius * 0.2, &mut buf);
                    ChordField {
                        bins: &f.bins,
                        live: &state.live,
                        puffs: &f.puffs,
                        holes,
                    }
                    .amount(a, rd, u0, u1, acc, stop)
                }
                Some(f) => {
                    // A hole changes the field (and so the integrator's
                    // steps) up to about two puffs away.
                    let reach = 2.0 * f.settings.max_reach();
                    let holes = holes_near(&state.holes, a, inv, t0, t1, |h| h.radius * 0.2 + reach, &mut buf);
                    FacetField {
                        grid: &shape.grid,
                        bins: &f.bins,
                        live: &state.live,
                        blend: f.settings.blend,
                        holes,
                    }
                    .amount(a, rd, t0, t1, acc, stop)
                }
                None => {
                    let holes = holes_near(&state.holes, a, inv, t0, t1, |_| 0.0, &mut buf);
                    VolumeField {
                        grid: &shape.grid,
                        density: &state.density,
                        holes,
                        step: self.config.tuning.volume_steps.step(shape.grid.voxel_size),
                    }
                    .amount(a, rd, t0, t1, acc, stop)
                }
            };
            stopped.then_some(())
        })
        .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FlatGround;

    fn config() -> Config {
        Config::new(Units::METRES_Y_UP, 128.0)
    }

    #[test]
    fn the_default_configs_are_valid() {
        for units in [Units::METRES_Y_UP, Units::INCHES_Z_UP] {
            for rate in [20.0, 64.0, 128.0] {
                assert_eq!(Config::new(units, rate).validate(), Ok(()));
            }
        }
        // As big a grid as there may be, and values at their limits.
        let mut c = config();
        c.tuning.grid_dims = UVec3::splat(256);
        c.tuning.floor_fraction = 1.0;
        c.tuning.sight_threshold = 0.0;
        c.tuning.timeline.start = 0.0;
        c.tuning.holes = None;
        assert_eq!(c.validate(), Ok(()));
    }

    /// A change that should make a configuration nonsense.
    type Spoil = fn(&mut Config);

    #[test]
    fn nonsense_configs_are_refused() {
        let cases: [(&str, Spoil); 16] = [
            ("tick_rate", |c| c.tick_rate = 0.0),
            ("tick_rate", |c| c.tick_rate = f32::NAN),
            ("units.metres_per_unit", |c| c.units.metres_per_unit = -1.0),
            ("tuning.voxel_size", |c| c.tuning.voxel_size = 0.0),
            ("tuning.volume", |c| c.tuning.volume = f32::INFINITY),
            ("tuning.floor_fraction", |c| c.tuning.floor_fraction = 1.5),
            ("tuning.floor_fraction", |c| c.tuning.floor_fraction = f32::NAN),
            ("tuning.lumpiness", |c| c.tuning.lumpiness = f32::NAN),
            ("tuning.sight_threshold", |c| c.tuning.sight_threshold = f32::INFINITY),
            ("tuning.timeline.lifetime", |c| {
                c.tuning.timeline.lifetime = f32::INFINITY
            }),
            ("tuning.facets.size", |c| c.tuning.facets.size = f32::NAN),
            ("tuning.crystals.spin", |c| c.tuning.crystals.spin = f32::NEG_INFINITY),
            ("tuning.holes.bullet_radius", |c| {
                if let Some(h) = &mut c.tuning.holes {
                    h.bullet_radius = f32::NAN;
                }
            }),
            ("tuning.grid_dims", |c| c.tuning.grid_dims = UVec3::splat(480)),
            ("tuning.grid_dims", |c| c.tuning.grid_dims = UVec3::new(260, 256, 256)),
            // Too big to round up in 32 bits.
            ("tuning.grid_dims", |c| c.tuning.grid_dims = UVec3::splat(u32::MAX)),
        ];
        for (field, spoil) in cases {
            let mut c = config();
            spoil(&mut c);
            let e = c.validate().expect_err(field);
            assert_eq!(e.field(), field);
            assert!(e.to_string().starts_with(&format!("Config::{field} is ")), "{e}");
        }
    }

    #[test]
    #[should_panic(expected = "Smokes::new: Config::tick_rate is 0: it must be above 0")]
    fn a_world_with_a_nonsense_config_panics() {
        let mut c = config();
        c.tick_rate = 0.0;
        Smokes::new(c, FlatGround::default());
    }

    #[test]
    #[should_panic(expected = "fill_cloud: Config::tuning.voxel_size is -0.3: it must be above 0")]
    fn filling_with_a_nonsense_config_panics() {
        let mut c = config();
        c.tuning.voxel_size = -0.3;
        fill_cloud(
            &c,
            &CloudSpec::new(Vec3::ZERO, 0, 1, Style::Volumetric),
            &FlatGround::default(),
        );
    }

    #[test]
    fn spec_builders_set_their_fields() {
        let timeline = Timeline {
            lifetime: 9.0,
            ..Timeline::default()
        };
        let growth = WindGrowth {
            ahead: 4.0,
            ..WindGrowth::default()
        };
        let spec = CloudSpec::new(Vec3::ZERO, 3, 1, Style::Crystal)
            .with_wind_growth(growth)
            .with_volume(40.0)
            .with_timeline(timeline);
        assert_eq!((spec.volume, spec.timeline), (Some(40.0), Some(timeline)));
        assert_eq!(spec.wind_growth, Some(growth));
        assert_eq!(spec.grows(), None, "only volumetric clouds grow");
    }

    /// Summaries, not megabytes of voxels.
    #[test]
    fn debug_summarises() {
        let mut smokes = Smokes::new(config(), FlatGround::default());
        let id = smokes.pop(CloudSpec::new(Vec3::ZERO, 0, 4, Style::Volumetric));
        smokes.pop(CloudSpec::new(Vec3::new(20.0, 0.0, 0.0), 0, 5, Style::Faceted));
        let world = format!("{smokes:?}");
        assert!(
            world.contains("clouds: 2, pending_fills: 2") && world.len() < 300,
            "{world}"
        );
        let view = format!("{:?}", smokes.view(640));
        assert!(view.contains("tick: 640, clouds: 2"), "{view}");
        let cloud = format!("{:?}", smokes.cloud(id).expect("the cloud"));
        assert!(cloud.contains("filled: true") && cloud.len() < 500, "{cloud}");
        let state = format!("{:?}", smokes.view(640).clouds().next().expect("a cloud").state);
        assert!(state.len() < 2000, "{state}");
    }
}
