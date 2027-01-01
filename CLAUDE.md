# CLAUDE.md

Notes for Claude Code sessions (and humans) working on this repository. Read
this first; `ROADMAP.md` has what is left to do.

## What this is

Smokescreen (https://github.com/VagabondTech/smokescreen, by VagabondTech):
smoke for games, as a plugin for Bevy 0.20, in two crates in one workspace:

- **`smokescreen/`**: the simulation, with no engine in it. Flood fill, a
  cloud's shape over time, bullet and explosion holes, and the sight rule
  (`occlusion`, `blocks_sight`). Runs on caller-supplied ticks, in caller
  units, bit-identical on every platform. Depends only on `glam` and `libm`
  (and `serde`, behind a feature of that name, off by default).
- **`bevy_smokescreen`** (the repository root): the Bevy plugin. Draws what
  the core computes in one of three looks, wraps it in ECS conveniences
  (`Smoke` component and presets, `SmokeVision`, `SmokeObstacle`), and has a
  per-camera quality dial.

The three looks (`Style` in the core, `SmokeStyle` in Bevy):

| Style | Drawn by | Rule (`occlusion`) |
|---|---|---|
| Volumetric | raymarch of a baked 3D texture (`src/render.rs`, `src/shaders/smoke_{bake,march,composite}.wesl`) | density integrated along the segment, a sample every voxel (`Tuning::volume_steps`), each voxel's density interpolated as the GPU's sampler does (`DensityTable`) |
| Faceted | sphere tracing of blended polyhedra (`src/shaders/smoke_facet*.wesl`) | chord through the blended SDF (`FacetRule::Exact`; `blocks_sight` decides most lines from exact chord bounds and traces those within 2 cm of the threshold: about half a volumetric check grown, twice one mid-fade), through each puff's polyhedron clipped to the ball of its room (`FacetRule::Chords`, exact chords, about as cheap as `Core`, conservative) or through each puff's inscribed sphere (`FacetRule::Core`, cheap, conservative) |
| Crystal | ordinary meshes, one entity per puff (`src/crystal.rs`) | exact chord through the union of convex polyhedra (`smokescreen/src/chords.rs`); with `sight_threshold = 0` the picture and the rule agree exactly |

## Commands

```sh
cargo test -p smokescreen --release         # core tests, ~10 s
cargo test -p smokescreen --release --features serde  # with the serde feature's tests (tests/serde.rs)
cargo test -p smokescreen --test random -- --ignored  # 1,000 random scenes, about a minute
cargo test -p bevy_smokescreen              # builds every example, runs the README's and llms.txt's examples as doc tests
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features serde -- -D warnings  # both crates' serde feature
cargo fmt --all                             # rustfmt.toml: max_width = 120
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
cargo bench -p smokescreen                  # fill and query timings: the README's performance tables
cargo run --release -p smokescreen --example server
cargo run --example presets                 # every preset and look; also basic, minimal, demo, units, viewmodel
```

- Bevy 0.20 needs Rust 1.97.1 (`rust-version` in `Cargo.toml`).
  `smokescreen` needs 1.88; clippy's `incompatible_msrv` lint flags newer std
  APIs, and CI builds it with 1.88. The workspace uses resolver 2 so that
  this lower `rust-version` doesn't hold Bevy's dependencies back.
- The README's and `smokescreen/README.md`'s Rust code blocks are compiled as
  doc tests (`ReadmeDoctests` in each `lib.rs`): keep them compiling, and
  mark blocks that can't stand alone `ignore`.
- `llms.txt` maps both crates' API for coding assistants, with recipes;
  its Rust blocks are doc tests too (`LlmsTxtDoctests` in `src/lib.rs`).
  Change it with the public API. Its blocks stay complete and runnable as
  they are: full `use` lines and no `#`-hidden lines (the raw file shows
  them), and every non-Rust block tagged (`toml`, `text`), as rustdoc
  compiles untagged ones as Rust. Its glTF recipe needs Bevy's scene types,
  which the dev-dependencies enable for native targets only. Its docs.rs
  links name items' pages: check them against `cargo doc`'s output when
  items move. The plugin's package ships it; `CLAUDE.md` stays out.
- The browser build of the demo: `web/README.md` and
  `.github/workflows/web.yml` (`--features webgpu`, `--profile web`).
- Scripted captures (screenshots, measurements) are driven by environment
  variables; see the module docs at the top of `examples/demo.rs`,
  `examples/units.rs`, `examples/presets.rs` and `examples/viewmodel.rs`.
  The demo's captures draw offscreen, without a window, so they work on a
  locked screen and without a display (a window's screenshots come out
  black while a Mac's screen is locked); its `video` script records the
  README's clips frame by frame. The other examples' captures need a
  window: on a headless Linux machine, `xvfb-run -a`.
- `tools/fairness.py` and `tools/agreement.py` (numpy, Pillow) turn the
  demo's `tiers` and `agreement` captures into reports. The `agreement`
  run takes the demo's style: volumetric smoke is drawn as its
  transmittance (`SmokeSettings::debug_transmittance`, tonemapping off),
  and `SMOKE_DEMO_SWEEP_AGE` and `SMOKE_DEMO_NOISE=0` set its age and
  turn off its noise.
- For quicker local builds you can add a `.cargo/config.toml` (ignored by
  git) with `lld` as the linker and lower `opt-level`s.

## Invariants: don't break these

1. **Determinism (`smokescreen`).** Only `+ - * /`, `sqrt`, comparisons,
   `floor`/truncation and integer maths on `f32`, in a fixed order. Sines,
   cube roots and the like come from `libm` (`smokescreen::math::{sin_cos,
   cbrt}`). No fused multiply-add, no glam SIMD types (`Vec3A`, `Quat`,
   `Mat4`, `Vec4`), no `HashMap`/`HashSet` iteration, no threads or clocks.
   `smokescreen/clippy.toml` forbids the std functions and types that would
   break this; keep clippy clean.
2. **The determinism hash.** `smokescreen/tests/determinism.rs` hashes
   10,000 query results over the lives of eight clouds (all three styles, a
   line and a box source, holes, metres and Z-up inches, the exact and core
   facet rules, both volumetric steps); the metres and inches runs again
   under the chord rule, apart (`EXPECTED_CHORDS`, so adding that rule left
   `EXPECTED` alone), with explosions that walls stop (`EXPECTED_WALLS`) and
   with crisp ones (`EXPECTED_CRISP`); and separately levels voxelised from
   meshes (`EXPECTED_MESHES`) and from boxes thinner than the gap between two
   voxels as `BoxObstacles` tests them (`EXPECTED_THIN`), with clouds filled
   in them, clouds popped right against walls (`EXPECTED_STARTS`), smoke
   walls there (`EXPECTED_LINES`), explosions there that walls stop
   (`EXPECTED_BLASTS`), and clouds and smoke walls popped a little under a
   terrain (`EXPECTED_SUNK`); and how wind goes through the test level
   (`EXPECTED_WIND`), and clouds that grow with it there, in metres and in
   Z-up inches (`EXPECTED_GROWTH`).
   All twelve must match on every platform. If you change results on purpose,
   re-record them and check them on x86-64 *and* aarch64 (CI runs macOS ARM,
   Linux and Windows).
   Locally, aarch64 under emulation:
   ```sh
   CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
   CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUNNER="qemu-aarch64 -L /usr/aarch64-linux-gnu" \
   cargo test -p smokescreen --release --target aarch64-unknown-linux-gnu --test determinism
   ```
   Changes that shouldn't change results (speed-ups, refactors) must leave
   the hash alone: that is the regression test.
3. **Fills don't depend on how they are split.** The fill
   (`smokescreen/src/fill.rs`) is a state machine that stops after any small
   step. Work is charged in units of about 10 ns; a piece that can't be
   split calls `work.begin(n)`, which waits for a fresh tick rather than
   overrunning one. `split_fills_are_identical` and
   `any_budget_gives_the_same_cloud` check the result is the same whatever
   the budget, and `any_budget_finds_the_same_way_out_of_a_wall` also that no
   tick asks the level more than its budget and one small step allow. A cloud
   that grows with the wind is filled again every second, and the same goes for
   those fills: `everyone_finds_the_same_cloud` in `tests/wind_growth.rs` has
   them worked out in time, with next to no time, by a late joiner, and by
   someone who hears of the wind late.
4. **Queries allocate nothing** (`queries_do_not_allocate`). Use stack
   buffers (`holes::HoleBuffer`, `chords::Intervals`), and set a large one
   up only once it's needed: the one for holes alone took 8 % of a check
   that met none.
5. **Fairness.** First between players: everyone must see the same smoke,
   whatever their quality-dial step, and whatever their machine's clock
   says: what is drawn follows the drawn tick only (the volumetric noise
   moves on it and `SmokeClock::draw_fraction`; the demo's
   `SMOKE_DEMO_CLIENT_CLOCK` must change no pixel). No step may change a
   cloud's shape (only how precisely it is drawn), and where steps can't
   agree exactly the cheaper one errs towards more smoke (volumetric noise
   falls a little differently from step to step:
   `tools/fairness.py --volumetric` fails if more than 1 % of a view's smoke
   pixels let 0.3 more of the scene through than at the best step; the
   demo's views reach 0.65 %, the far smoke mid-fade at the cheapest step.
   With a blast's clearing in it, `SMOKE_DEMO_SWEEP_BLAST`, that smoke is
   down to some hundred pixels, and passes 1 % at a few moments, 1.35 % at
   most: judge a change by several of them. So does smoke that grows with the
   wind, `SMOKE_DEMO_GROWTH=1`: at age 16.5 it's 3.1 % in wind 3, 19 of 610
   pixels, and 0.3 % a second earlier).
   Then against the rule: the faceted and crystal pictures never show
   through anything the rule blocks. The volumetric noise does, most while a
   cloud fades or a blast thins it, unless
   `SmokeSettings::noise_within_rule` is `Capped` (the
   noise may take at most `sight_threshold` less ln(100) / extinction from
   any ray, the march's `budget`) or `Filled` (the march fills the opacity
   it took back in at the end, from its sum of the rule's cloud); the
   empty-space jumps charge what they skip to either. Check with the demo's
   `agreement` (`SMOKE_DEMO_TIER` for any step) and `tiers` captures and the
   tools (`tools/overlay.py` paints the disagreements).
6. **Units.** The core works in metres, Y up, internally; everything public
   is in the caller's units (`Units`). Renderers draw in the internal frame
   and convert per view.
7. **Holes are events with ticks.** Renderers read hole shapes from
   `CloudState::holes` (and crystal puff sizes from `CloudState::live`);
   never re-implement the timing curves in shaders. Volumetric holes are
   drawn with `HoleShape::drawn_edge`: a crisp explosion's edge a little
   further in than the rule's, as the voxels round it off and the rule would
   block what shows through.
8. **Samples skip solid voxels.** Volumetric density is the trilinear
   average of the *open* voxels' densities only (`grid::sample_open` over
   the cloud's `DensityTable`: density per voxel first, then interpolated,
   the GPU's order; on the GPU the filtered baked density divided by the
   filtered open mask, `smoke_open_atlas`), so smoke stays dense right up
   to walls, and the rule counts the density the picture draws (check
   with the demo's volumetric `agreement` run, `SMOKE_DEMO_NOISE=0`, and
   `tools/agreement.py`). The march reads light the same way (the bake
   stores none for solid voxels, and all of it is divided by the open mask),
   so none comes through a wall. Faceted puffs are lit without the mask, up
   to two voxels past their region: `light::visibility` gives the solid and
   the unknown voxels there the light of the open ones before them, which
   nothing else reads. The fill pads solid voxels a
   wall only clips (`occupancy::PADDED`, open to samples; the `Pad*` stages
   in `fill.rs`), never where smoke could show past a wall
   (`unsafe_to_pad`). The core and the shaders must keep doing the same
   thing, and `VoxelObstacles` must keep answering `is_blocked` and
   `is_inside` exactly as its source would at the tuning's voxel size: the
   fill asks at points computed from each voxel's lattice index in the
   caller's units (`fill::level_center`; `reach.rs` asks there too), and
   `VoxelObstacles` computes its cells' centres the same way
   (`Lattice::centre`); keep the two in step to the last bit. It knows what's
   inside only for solid voxels and the open ones beside them, so the fill
   may ask `is_inside` of no others (`fill::Side::Clear`).
   `tests/walls.rs` covers all of it.
9. **Every cloud that counts is drawn.** `Tuning::max_clouds` (default 32)
   caps the clouds the rule counts; the renderer has 32 slots. Crystal
   clouds need no slot.
10. **No smoke grows unless it asks to.** One without `wind_growth` is the
    same to the bit whatever the wind: the other eleven hashes say so. And the
    demo's captures without `SMOKE_DEMO_WIND` and `SMOKE_DEMO_GROWTH` came out
    the same to the byte as before there was any of this. With a wind the
    atlases are larger, and a level of 255 moves here and there, as coordinates
    round differently in them.

## Where things are

| Path | What |
|---|---|
| `smokescreen/src/world.rs` | `Smokes` (pops, holes, ticks, fill budget, snapshots and pinned views, queries), `Tuning`, `Config` and `Config::validate`, `CloudSpec`, `CloudSource`, `View` |
| `smokescreen/src/fill.rs` | The fill state machine: the voxel a grenade's smoke starts from, spread, padding clipped wall voxels, bricks, sample cells, halo, region and air distance transforms, puff seeding, binning; sources |
| `smokescreen/src/grid.rs` | The fill grid, bricks and front bounds for skipping, sample cells (walls, and samples that read nothing), chamfer distance transforms |
| `smokescreen/src/volume.rs` | Volumetric rule: density integral, skipping empty bricks, inactive parts and samples that read nothing |
| `smokescreen/src/facets.rs` | Polyhedra, puffs, bins, the blended faceted SDF and its exact integrator |
| `smokescreen/src/chords.rs` | Crystal, faceted-chord and faceted-core rules: exact chords through convex pieces; `ChordBounds`, the exact faceted rule's bounds for `blocks_sight`; `hole_spans`, the holes along a line |
| `smokescreen/src/holes.rs`, `timeline.rs` | Hole events (`Impact`, as given) and shapes; a cloud's life, the density model and `DensityTable` |
| `smokescreen/src/reach.rs` | Whether an explosion has a straight line to a cloud (`HoleSettings::explosion_through_walls` off) |
| `smokescreen/src/level.rs` | `Level` trait, `FlatGround`, `BoxObstacles`, `VoxelObstacles` (from boxes, a closure or triangles, with winding numbers for which side of a mesh is solid; to and from bytes) |
| `smokescreen/src/wind.rs` | How wind goes through a level (`Wind`), worked out once: what `Level::air` answers with after `VoxelObstacles::with_wind` or with `SmokePlugin::wind_round_obstacles` |
| `smokescreen/src/downwind.rs` | Clouds that grow with the wind (`WindGrowth`): where their points go, a fill a second from there, and what's between two fills (`Between`). `fill.rs` has the steps that are cheaper downwind (`Drawn`), `world.rs` the winds |
| `smokescreen/src/light.rs` | Sun and sky visibility per voxel, for renderers |
| `smokescreen/tests/` | `fill`, `queries` (late joiners too), `styles`, `walls`, `wind_growth`, `determinism`, `random`, `serde` (only with the feature) |
| `src/lib.rs` | Plugin, `Smoke` and presets, `SmokePopped` and `SmokeEnded`, `SmokeVision`, `SmokeClock`, systems |
| `src/render.rs` | Atlas, uploads, bake, raymarch, faceted passes, composite |
| `src/fire.rs`, `src/shockwave.rs` | `Fireball` and `Shockwave`, and what a frame's picture needs of each. Looks: nothing of them is in the core or in any rule |
| `src/spread.rs` | How both find their way out: `Fuse`, and a flood fill of their own on worker threads, which keeps the corners the way turned round |
| `src/render/` | Drawing them: `blast.rs` is what they share, `fire.rs`, `shockwave.rs` |
| `src/crystal.rs` | Crystal meshes and the per-frame puff sync |
| `src/obstacles.rs` | `SmokeObstacle`: voxelises marked meshes into the level |
| `src/quality.rs` | The dial, the budget controller, and the march's resolution by distance (`march_resolution`, kept in `SmokeQuality`) |
| `src/setup.rs` | Warnings for setup mistakes: `SetupWarnings` logs each once per app (the plugin tests read it); the checks sit in the systems that already see each mistake, so none costs a frame anything |
| `src/shaders/` | WGSL (`.wesl`); `smoke_common.wesl` mirrors the `Gpu*` structs and limits in `render.rs` |
| `examples/` | `basic` (the README's quick start without the bot: keep the two alike), `minimal`, `presets`, `blasts`, `demo` (also scripted captures and the README's clips), `viewmodel`, `units` |
| `tools/` | `agreement.py`, `fairness.py`: reports from the demo's captures |
| `web/` | The page that hosts the browser build of the demo |
| `docs/design.md` | How it works, measurements; keep it in step with the code |
| `docs/media/` | The README's clips: recorded by the demo's `video` script, encoded by `tools/encode_clips.sh`; remake them when the look changes. The first, `film.avif`, is a film cut outside the repository (the owner has it, with how to make it again), encoded by `tools/encode_film.sh`, whose comments say what Safari needs of a long clip. `hero.webp` was the first until 0.2.2: keep it, as the pages of 0.2.2 and earlier on crates.io and docs.rs load it from `main` |
| `README.md`, `CHANGELOG.md`, `CONTRIBUTING.md`, `ROADMAP.md` | For users and contributors; record user-visible changes in the changelog |
| `llms.txt` | The API on one page with recipes, for coding assistants; compiled as doc tests, shipped in the plugin's package, served on the demo's site |

## Gotchas

- Which voxel a grenade's smoke starts from against a wall (`Start::new` in
  `fill.rs`) is a compromise. Under a terrain everything counts as inside, so
  a passage there looks like the hollow of a wall. "Outside first, wherever"
  sent every smoke popped by a bunker's front wall out of the bunker;
  "clear first" sent more of those in gaps behind crates through thin walls;
  taking what is inside before going further out left them stuck in the
  crate or wall. The order there did best of a dozen tried over some 90
  scenes. `tests/walls.rs` tests walls, cellars, bunkers and gaps: a change
  that helps one of them easily breaks another. If the voxel above the
  grenade's own is open, that one or its own is taken without asking, so
  smoke that isn't right against a wall or under something is as it always
  was. The points of a smoke wall that lie in a wall (their own voxel and the
  two above solid) go by that order only if all of them do: with every such
  point looking for a voxel, a line that ends in a thin wall starts smoke
  past it.
- Smoke popped with an open voxel round it and a solid one above is either
  under a low ceiling or a little under the ground (`out_of_the_ground` in
  `fill.rs`). Only `is_inside` tells, and under a terrain a cellar's air
  counts as inside too. So it looks only at the nine voxels two up, which a
  roof of a voxel or more fills. A search further up or to the sides brings
  more smoke out of the ground or a hollow wall, and out of rooms as well.
- Which voxels an explosion's lines start from (`reaches` in `reach.rs`) is a
  rule of its own, as it may have two starts and a grenade only one. The
  first, the nearest open voxel, is kept even when it looks like the hollow
  of a wall: in a bunker under a terrain it's right. The second goes from
  the nearest voxel middle in open air through voxels that something only
  reaches into. One step of that is enough but in narrow gaps, where it
  failed two to ten times as often as going on. A grenade's order for the
  second did worse in both ways: more explosions that clear nothing, and more
  that clear smoke through a wall.
- A mesh's face right between two voxels blocks the one behind it, whichever
  way it looks (`Boundaries` in `level.rs`). Four things about it are easy to
  get wrong. It's the boundary that moves, for the voxels on both sides of it:
  moving one voxel's side alone opens gaps in walls. It goes by what is inside,
  not by the triangles' facing alone: that sent all smoke popped within 10 cm
  of a thin wall's other face past the wall. And it moves in the row of voxels
  beside a face too, or the edge of a crate blocks the voxel past it. A rule
  that moved fewer of those had more voxels wrong, not fewer: judge a change
  by random levels of boxes on the lattice, like those of
  `meshes_on_the_lattice_block_their_own_voxels`. And a flat face is compared
  with a boundary once for both its voxels (`Boundaries::holds`): tested against
  the box of each, floors exactly 3 mm above a boundary were in neither, by
  rounding. Steeper ones cross it, so for them the boxes will do.
- Three things are called wind. `SmokeSettings::wind` is only the drift of the
  volumetric noise, a look. `SmokeWind`, `Smokes::wind` in the core, is the wind
  over open ground: an event with a tick, and a rule. `Level::air` is where that
  gets to in the level.
- Smoke that grows with the wind is never moved, but filled again. Moved, it
  looked like something solid being pushed. Seven things hold its look up. It
  spreads from where its points are and have been, never from where they will
  be, which gave fingers: steps downwind are cheaper instead. Some of it stays
  longer than the rest (`UNEVEN`), or what's left ends in a stem. Steps get
  dearer near the sides of its grid (`crowded`), or it ends flat there. Each
  fill has to fit into the grid of the one before it (`Drawn::within`), or the
  front jumps in a strong wind (`its_front_comes_on_evenly`). Between two fills
  it's each voxel's distance that goes over, not its density, or both show. Its
  billows hardly go along (`BILLOWS_CARRIED`): it grows over them. And a smoke
  wall has points along its line, a box out to its sides (`points`), or they
  get gaps and lose their ends (`walls_and_boxes_stay_in_one_piece`). A
  grenade's points are chosen as they always were: a change for the others
  needn't touch its clouds.
- Random scenes find what nobody thinks of (`tests/random.rs`): fills that hold
  nothing, one after another or past each other's grids, smoke walls longer than
  their grid, smoke that never ends. The long run found two bugs in its first
  ten minutes. So run it after any change to the core, in a debug build: in a
  release build a number that wraps round often goes unnoticed.
- Fill n of such a cloud goes by the winds up to the tick of fill n − 2, so
  there's a second to work on it. `Downwind::wind_changed` forgets what was
  worked out without knowing a wind, and `Smokes::wind` whether explosions
  reached the cloud: kept, two machines that heard of a wind at different times
  disagreed about a blast.
- Each fill is lit once (`SmokeLighting`, by the fill's address), and the light
  of the cloud in between comes from its two fills' (`Between::light`). Lit
  again at every tick, a cloud took 2 ms of a worker thread each time.
- The wind's cells (`Flow::through` in `wind.rs`) start at every other voxel
  of the world, not of the region, or a region that grows by a voxel changes
  the wind beside every wall (`a_larger_region_gives_the_same_wind`). On the
  coarser grids how open a face is comes from the finer faces, never from
  coarser voxels: the ground would cut cells off, and it would hardly
  converge. Cells settle a row at a time, every other row first, and after
  the coarser grid in the opposite order: rows let the compiler use wide
  registers, and conjugate gradients need it to be the same from either side.
  Stopping sooner (`CLOSE` at 1e-2) saves a quarter of the time, and leaves
  the wind 4 to 5 % off in places. One settling a cycle instead of two is
  slower. It takes 12 steps in the test level, 20 in a town and the full 40 in
  a large building of rooms with thin walls: judge a speed-up on all three.
- On a large level the wind takes ten times as long as the voxels. So
  `WindBuild` (`src/obstacles.rs`) gives smoke a moved mesh's voxels at once,
  with the wind there was, and works out one wind at a time behind them. Only
  the first level waits for its wind, so that whoever sees a `SmokeLevel` has
  both (`new_voxels_dont_wait_for_their_wind`).
- The demo's parts that come with the wind each get a switch: a key, a button
  for phones, and a setting (V and `SMOKE_DEMO_WIND` for the wind, N and
  `SMOKE_DEMO_GROWTH` for smoke that grows with it). Whoever plays it has them
  on from the start. Scripted captures have them off unless the setting asks, so
  that the README's clips and figures stay comparable. Where the
  `agreement` captures measure what shows through a smoke, no streaks of air are
  drawn: over a smoke they'd count as holes in it.
- The smoke composite runs in Bevy's `Core3d` schedule between
  `main_opaque_pass_3d` (and the transmissive pass) and
  `main_transparent_pass_3d`. With MSAA, the overlay passes draw into
  `ViewTarget::get_color_attachment()` (the multisampled texture) with exact
  edges (below), and when the camera's `Transparent3d` phase has items, so
  Bevy's transparent pass continues from it. Otherwise they draw into the
  resolved image (`get_unsampled_color_attachment()`), which skips loading,
  storing and resolving the multisampled target: about 0.2 ms a frame at
  1080p on an Apple M4. So without exact edges each overlay pipeline exists
  for both sample counts (`OverlayPipelines`). The multisampled texture can't
  be dropped once it's resolved: Bevy's wireframes and other plugins' passes
  load it. Bevy's render internals change every release: expect this file to
  need work on each Bevy upgrade.
- With MSAA, everything that draws smoke or fire goes by the farthest of a
  pixel's depth samples (`farthest_depth` in `smoke_common.wesl`), the march
  and the composite by the same one. By the first, as they did, what's behind
  a smoke showed in a line along the edges of things in front of it
  (`smoke_and_fire_go_by_all_of_a_pixels_depth_samples` catches a pass that
  does). Shockwaves go by the first on purpose: by the farthest they'd bend
  such edges away. Keep the reads written out: in a loop over the samples each
  waited for the last, four times the cost on the M4. Having the march mark
  the texels whose samples lie apart, so that the composite reads one sample
  of the others, cost more than it saved.
- Laid over whole pixels, smoke hides thin things in front of it: a mesh fence
  was gone. So with `SmokeCamera::exact_edges` the overlays draw only onto the
  samples behind where the smoke begins, by one depth for each pixel (`drawn`
  in `smoke_common.wesl`, `begins` in `smoke_composite.wesl`). Judge a change
  to it by things in front of, inside, touching and between smokes, at the
  cheapest dial step too. Two numbers hold it up. The beginning must be early
  (`NOT_YET`, in both marches), or things inside a smoke get an outline. And
  all samples on the same surface as the farthest one get the smoke (`SAME`),
  or it breaks up where it thins out over the ground. An opaque ray of a
  smoke brings its beginning along in the smoke texture's alpha, as less than
  0 (`store` in `smoke_march.wesl`): what reads that alpha must clamp it.
- The overlays have two ways to keep off the other samples (`ExactEdges` in
  `render.rs`), and both must draw the same picture, byte for byte: a sample
  mask on Metal, and elsewhere the depth test. The mask is cheaper on the M4,
  but for Vulkan wgpu 30 writes it in a form the standard forbids
  (gfx-rs/wgpu#7311): validation layers report it, and drivers may do anything
  with it. wgpu's no-op backend and Metal say nothing about that, so a change
  to these shaders needs its SPIR-V checked (`spirv-val`) or a run on Vulkan.
  On a Mac, Chrome's software Vulkan driver does: build with wgpu's
  `vulkan-portability` feature, and set `WGPU_BACKEND=vulkan`,
  `DYLD_LIBRARY_PATH` to the `Libraries` folder in Chrome's framework and
  `VK_DRIVER_FILES` to the `vk_swiftshader_icd.json` in it.
- `prepare_smoke_views` asks for every overlay pipeline on a camera's first
  frame, smoke or no smoke, and a new one must be asked for there too.
  Nothing stands in for an overlay that isn't compiled, as the general
  march does for its kernels: the smoke isn't drawn. Asked for once a smoke
  was in view, as they were in 0.2.0, they held that frame up on macOS
  (Bevy compiles there on the spot) and left the smoke missing for a while
  elsewhere (it compiles in the background). The unit test
  `the_first_smoke_in_view_finds_its_pipelines_made` catches that.
- What is prepared for a camera each frame (`ViewSmoke`, `ViewFires`,
  `ViewWaves`) goes with its `SmokeCamera` (`forget_view` in `render.rs`):
  list a new one there. The systems that prepare them don't see a camera
  without `SmokeCamera`, so they can't take them off it. Left on, their passes
  read a depth texture that isn't made readable any more, and wgpu's refusal
  quits the app.
- `gather_point_lights` reads `ViewVisibility`, which Bevy clears in
  `VisibilitySystems::VisibilityPropagate` and sets again in
  `CheckVisibility`: keep it ordered after `CheckVisibility`. Read before
  that, every light reads as hidden and no flash lights the smoke (the
  plugin test `point_lights_that_reach_the_view_light_the_smoke` fails).
- Keep `MAX_SLOTS`, `MAX_HOLES`, `MAX_LIGHTS` and the `Gpu*` struct layouts
  in `render.rs` in step with `smoke_common.wesl`. `limits_match_the_shaders`
  checks the constants, and that `GpuGlobals`, one uniform buffer, stays
  within the 64 KiB WebGPU allows. Every drawn smoke's holes share
  `GpuGlobals::holes`: 512, the default 16 for each of 32 slots.
- Atlases per slot: source (distance, sun, sky, region), open mask (R8),
  density and lit (baked on the GPU). The march and the lighting bake bind
  the open mask. All slots' tiles are the same size. They grow once, to hold
  `Tuning::wind_grid_dims` too, when there's a wind or a cloud that grows
  (`SmokeFrame::tile`), and never shrink. A smaller grid's last texels are
  repeated over the rest of its tile (`in_tile`), as a sample from past the grid
  has to read what it does in a tile of the grid's size. Tiles of 64 for 32
  slots are 2,048 texels long, all that WebGPU and Metal allow.
- The volumetric march's samples lie on a sequence fixed by the ray alone
  (`Seq` in `smoke_march.wesl`: `t_k = u0·r^k − 1/g`, the step
  `base_step·(1 + t·growth)` started at the camera), so a ray may start or
  jump anywhere along it without any sample moving as a smoke's boxes
  change tick by tick. Keep it that way: samples anchored to a smoke's box
  (how it was first done) made the noise crawl whenever a ray started at a
  box that changed, and skipping that only dropped fetches while the samples
  stayed put measured as a cost on the M4 (a lane that skips a fetch saves
  nothing while the rest of its SIMD group fetches). A change to the
  sequence changes the picture: compare the
  tier sweep's frames grown and at `SMOKE_DEMO_SWEEP_AGE=0.8` and `16.5`
  before and after, and run `tools/fairness.py` on them.
- The march's resolution close up comes from a depth measured on the GPU
  (`SmokeCamera::measured_depth`; `read_back_depths` in render.rs) and read
  three frames late (`MEASURED_LAG` in quality.rs). The demo's captures
  wait for the GPU every frame (`wait_for_gpu`), so the measurement lands
  on the same frame every run and captures stay reproducible; without the
  wait it lands when the GPU is done. A capture that must not depend on it
  can turn it off per camera.
- Skipping the samples inside a smoke's occupied box that read nothing
  (the 4³ bricks the rule skips) does not pay on the M4: tried twice in
  the march, dropping their fetches and jumping them outright, it cost
  5–15 % close up and at mid-range both times. The lookups cost more than
  what they save in a loop that is ALU-bound and runs in lockstep.
- Skipping the noise where a ray is already nearly opaque doesn't pay
  either: a test around the noise read in every sample cost 4–12 % close
  up even where it skipped nothing (one that changed no pixel cost 10 %),
  and a SIMD group keeps the pace of its rays through thin smoke, which
  never get nearly opaque. Skipping it only where no noise value could
  leave smoke, which is exact, fared no better: the test on the sample's
  density before the noise read cost 5–7 % even where it never fired, and
  skipping 36 % of the noise reads halfway through the fade only won that
  back. Ending rays sooner paid instead: a ray ends once less than 5 % of
  the scene shows through (`OPAQUE_BELOW` in `smoke_march.wesl`), 8–9 %
  cheaper close up by default for at most 6 levels out of 255, and 7 %
  with `Filled`, which then fills from where its march turns opaque.
  `Capped` goes on to 1 %: its budget is worked out from it, and at 5 %
  the larger budget kept rays reading the noise for longer, 15 % slower.
  Taking every second sample once less than a quarter of the scene shows
  through paid much less: 2–4 % close up at the top three steps while a
  cloud is grown or blooming, barely above the noise, and nothing halfway
  through the fade, so it was left out. Its test on the transmittance
  cost nothing.
- The march is just as touchy about state carried along the ray. The
  noise budget's bookkeeping (two floats and a few operations per sample)
  cost 9–14 % close up at the top dial steps even when it limited nothing,
  so `SmokeSettings::noise_within_rule`'s modes are compiled in only when
  chosen (`NOISE_CAPPED`, `NOISE_FILLED`): six march pipelines, three
  modes with and without MSAA, plus the single-smoke kernels below. Going
  back over what an empty-space jump skipped, to draw a cloud's edge
  exactly, cost 12–17 % close up for no visible change with the noise on.
  Fewer fetches don't pay on their own either. Reading density and the
  open mask in one fetch, and the lighting only where the noise leaves
  smoke, took 14–23 % of the fetches out close up and saved nothing.
  Reading the lighting once per voxel's worth of samples took 22–26 % out
  and cost 2–6 % on a grown cloud, as it carried the light along the ray.
- The march is short of registers rather than arithmetic on the M4. One
  dispatch per smoke with a kernel compiled for one smoke (`SINGLE_SMOKE`:
  no per-ray interval arrays, the slot in `view.params.z`, so its data is
  the same for the whole dispatch) made the best step 27–32 % cheaper
  close up; compiling out the unused point-light code (`NO_POINT_LIGHTS`)
  was worth 8 % once the arrays were gone and nothing before. Taking a
  third of the sample loop's instructions out (constants folded per smoke,
  coordinates advanced along the ray) made it 6–7 % slower, with the slot
  uniform or not. `render.rs` picks per camera and frame: smokes whose
  screen rectangles come close are marched together, one dispatch per group
  (`march_groups`), by the general kernel; a smoke on its own by the
  single-smoke one. The general kernel's per-ray arrays have room for 8
  smokes (`RAY_SMOKES_8`) where no point on screen lies in more than 8 of
  the group's rectangles (`most_overlapping`): its overlapping path reads
  them at every sample, and the short arrays made two overlapping smokes
  32–39 % cheaper close up, 39–47 % with the light code out too (it was
  worth 4–11 % there). Groups that need more fall back on the 32-slot
  kernel. The kernels share the one-smoke path's text through
  `@if(SINGLE_SMOKE)`: keep it shared, so they draw the same pixels.
- Blasts are set off and despawned in `SmokeSystems::Simulate`, which runs on
  servers too: only finding their ways and drawing them needs a renderer.
  Everything about them goes by the drawn tick (`spread::age`), so an entity
  goes once its fire and its wave are both over as drawn, not as simulated.
- Where a blast starts (`open_spot` in `src/spread.rs`) is a compromise. Under
  a terrain a cellar's air counts as inside, just as the soil does, so a thin
  roof looks like the ground from below. It comes up from inside only if the
  voxel above it is solid with open air above that, and never if the nearest
  open spot is straight below: under a ceiling that's the room. Letting it
  come up from there too, counting the spot itself in `wall_to`, or putting
  open air before what's nearest sent more blasts out through the roofs of
  cellars. Asking only for a spot not below it left more of them under the
  ground in the corner between a slope and a wall.
- A fire is drawn after the smokes, so its march works out how much of it the
  ones in front hide, from their baked density cut as `detail_density` cuts it
  (`as_drawn` in `fire_march.wesl`: keep the two in step). By the uncut cloud,
  as it first was, no fire showed in a hole, and a strip of sky stood between
  a fire and the edge of the smoke before it.
- However many fires are in view, one pass marches them and one lays them over
  the scene, and so for shockwaves. Bevy's diagnostics count one span of a
  name a frame, so with a pass each only one of them would show in the
  timings (`every_blast_in_view_is_in_the_timings`). Every game compiles their
  pipelines on a camera's first frame, blasts or no blasts: only make those
  the camera uses (`a_blast_in_view_is_marched_until_it_is_over` counts them).
- Up close a fire is marched at a quarter of the resolution whatever the
  dial says, and an average over 3x3 rays evens its grain out before the
  composite (`resolution` in `src/render/fire.rs`, `fire_smooth.wesl`). Two
  things hold that up. Its skin must be deep enough in the march's pixels
  (`SKIN_PIXELS`): thinner, the average is less true than half the resolution
  with its grain. And the jitter must be interleaved gradient noise: a 3x3
  magic square of shares, exactly even over any nine rays, showed as a comb
  of teeth wherever a fire meets the ground at a slant. To judge a change to
  a fire's look, hold it still and compare it with a march of far shorter
  steps that skips nothing, also with walls in it and under a roof that isn't
  drawn. The grain moves with the fire's age, so two clips compare only at
  the same tick.
- Crystal puffs are plugin-owned entities (`CrystalPuff`). `sync_crystals`
  runs after transform propagation, so it writes `GlobalTransform` itself.
  It runs before Bevy's `VisibilityPropagate`, `CalculateBounds` and
  `AssetEventSystems`, so each puff is culled where it is now and drawn in
  the frame the rule counts it, with a new cloud's material; new puffs are
  spawned in place for the same reason. Unordered, Bevy's systems ran first
  and puffs switched on and off a frame late. The plugin test
  `every_crystal_puff_the_rule_counts_is_drawn` catches that.
- `SmokeObstacle` voxelisation runs on a background task; until the first
  level exists, new `Smoke` entities wait before popping.
- `SmokeVision` only reads. It answers from two views that
  `Smokes::pin_view` keeps out of the snapshot cache's turnover (the
  current tick and the drawn tick), prepared by `prepare_views` at
  `PreStartup`, after `advance_clock` in `PreUpdate`, and at the end of
  `SmokeSystems::Simulate`. A pinned view stays as it was when pinned,
  whatever the world does next: each `CloudState` points at its cloud's
  `Filled` (the fill, spec and timeline, made once when the fill is done)
  instead of indexing the cloud list. Games
  that move the clock or change the world mid-frame call
  `SmokeWorld::prepare_vision`; `SmokeVision` warns once when the clock
  has moved past its view. `build_frame` and `sync_crystals` still ask
  `world.view(drawn)`, which reuses the pinned snapshot when nothing
  changed, so the picture has every change.
- Without Bevy's `RenderPlugin` (a dedicated server) the plugin adds none
  of its drawing systems (they are added in `finish`). It registers its
  shaders and extraction only where a render world exists: without the
  renderer, registering shaders panics and extraction logs errors.
  `SmokeUploads` drops what it is given unless a render world drains it:
  kept, the queue held every cloud's grid. The plugin tests' headless app
  keeps `RenderPlugin` with no GPU backend, so the drawing systems run
  there; `server_app` builds a server's app. Neither has a render world:
  `noop_app` in `render.rs`'s tests has one, on wgpu's no-op backend, where
  wgpu checks every shader, pipeline and pass without a GPU, and what it
  refuses fails the test. That takes `wgpu` as a dev-dependency: keep it at
  the version Bevy uses.
- `SmokePopped` and `SmokeEnded` are triggered by `announce_smokes` in
  `PostUpdate` before `TransformSystems::Propagate`, so what observers
  spawn is placed that frame. Spawned after propagation (inside
  `SmokeSystems::Simulate`, say), an entity keeps `GlobalTransform`'s
  default, the origin, until the next frame's propagation, and is drawn
  there for a frame. A pop is so announced the frame after `pop_smokes`
  popped it; `retire_smokes` triggers whatever is still due before it
  despawns a smoke (one heard after it ended). `SmokeEntities` keeps which
  events each entity has had.
- Reflection. Bevy's remote reflection can't mirror the core's
  `#[non_exhaustive]` enums: `#[reflect_remote(smokescreen::Style)]`
  generates a check that matches every variant, which fails with E0004
  from another crate. An opaque wrapper compiles but can only be shown,
  not edited. So `Smoke::style`, `Smoke::wind_growth` and `CrystalPuff::cloud`
  are `#[reflect(ignore)]`, and the core has no Bevy (an optional
  `bevy_reflect` feature there was the alternative, left out to keep the
  core engine-free). A field added to a reflected struct needs a default
  for reflection (its type registers `Default`, or the field has
  `#[reflect(default)]`), or scene files saved by an earlier 0.2 release
  stop loading; `VolumetricQuality` and `FacetQuality` have no `Default`.
- `Smokes::impacts` gives back each impact as it was given: every hole
  entry keeps its `Impact` beside its metres, as converting the metres
  back doesn't always give the same bits (Z-up inches, say). The metres
  are computed as before, so the hashes held. serde_json 1.0.154 gives
  back every finite `f32` in the same bits (all 4,278,190,080 checked,
  with and without its `float_roundtrip` feature), which the docs say.
- GPU timings exist for an Apple M4 (Metal) and, as ratios only, for a
  software rasteriser. Metal's GPU timestamp queries lose the device, so on
  macOS the demo's tier sweep times whole frames instead; NVIDIA, AMD and
  Intel GPUs are still to try (`ROADMAP.md`).
- What is public. Each crate's API is what its docs show: the root, and
  the plugin's `prelude` and `quality`. `#![warn(missing_docs)]` keeps it
  documented. What the plugin or the tests need but games shouldn't call
  is `#[doc(hidden)]` on its definition (`missing_docs` reads the
  definition, not the re-export), and may change in any release, which is
  why the plugin depends on the core's exact version. Anything nothing
  outside its crate uses is `pub(crate)`. The core's modules are private
  except `grid`, `light` and `math`, which are hidden: a type defined in a
  hidden module escapes `missing_docs` even when the root re-exports it,
  so documented types live in private modules.
- Prose style in docs and comments: plain words, short sentences, British
  spelling.

## Sandboxed environments

Cloud sandboxes may have an older Rust and no access to rustup's servers.

- If cargo refuses because Bevy needs a newer rustc and `rustup update`
  can't reach the network, pass `--ignore-rust-version`: Bevy 0.20 builds
  with 1.97.0.
- If `rustup target add` is blocked (aarch64 for the determinism check,
  wasm32 for the browser build), put the standard library's sources for
  your exact rustc (the `library/` folder of rust-lang/rust at the commit
  `rustc -vV` prints, from GitHub) into
  `$(rustc --print sysroot)/lib/rustlib/src/rust/library`, and build with
  `RUSTC_BOOTSTRAP=1 cargo … -Zbuild-std=std,panic_abort --target …`.
- Without a GPU, Mesa's software Vulkan driver (llvmpipe) runs the examples
  and their scripted captures, slowly; the windowed ones also need
  `xvfb-run -a`. Use dev builds: release builds of Bevy can take longer than
  a tool call allows.
- The browser build can't be tried in such a sandbox yet: headless
  Chromium 141 offers WebGPU only through SwiftShader, whose device is lost
  at startup ("A valid external Instance reference no longer exists"), even
  for a plain Bevy scene. A newer Chromium may behave.
