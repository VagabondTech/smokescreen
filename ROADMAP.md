# Roadmap

What is done, what comes next, and ideas after that. Measured numbers come
from a 2-core 2.1 GHz cloud VM with a software rasteriser unless said
otherwise; an Apple M4 is 2.5 to 5 times faster on the CPU (the README has
both).

## Done

- **Engine-free core** (`smokescreen`): caller ticks, per-tick snapshots, a
  fill spread over ticks within a work budget (and sped up when a cloud is
  about to start), any units and up axis, bit-identical results on x86-64
  and aarch64, holes as tick-stamped events.
- **Three looks:** volumetric, faceted, and crystal (unblended polyhedra
  drawn as plain meshes; holes shrink whole puffs).
- **Rules:** volumetric density integral; faceted exact, chords or core
  (`FacetRule`; chords in 0.2); crystal exact. With `sight_threshold = 0` the crystal
  picture and rule agree pixel for pixel (beyond one-pixel silhouette
  edges, on the demo's agreement run). The volumetric rule works out
  density in the picture's order (per voxel, then interpolated), so
  without the noise the two agree too, and `SmokeSettings::noise_within_rule`
  (`Capped` or `Filled`) keeps the noise from showing through what the
  rule blocks (0.2).
- **The same noise for every player:** volumetric smoke's noise moves on
  the simulation's ticks (`SmokeClock::draw_fraction` between them), not on
  each machine's clock, so players drawing the same tick see the same
  billows (0.2).
- **Faster checks:** skipping the parts of a volumetric cloud the growth
  front hasn't reached or the fade has eaten (3× faster late in the fade),
  per-check hole filtering; both leave results bit-identical. Volumetric
  samples a voxel apart instead of half a voxel (`Tuning::volume_steps`), a
  third cheaper, and crystal checks work out each puff's chord once per
  line instead of in every bin cell that lists it, half the cost (0.2).
- **General-purpose clouds:** sources (point, line, box), presets
  (`grenade`, `wall`, `gas`, `fog_bank`, `steam_vent`), `Tuning::max_clouds`
  so every cloud that counts is drawn, pop order independence.
- **Level from meshes:** `SmokeObstacle` voxelises marked meshes;
  `VoxelObstacles::from_triangles`, `to_bytes` and `from_bytes`.
- **Renderer:** smoke composited before transparent objects (MSAA-aware),
  32 slots, a viewmodel example.
- **Smoke against walls:** samples average only the open voxels, and the
  fill pads voxels a wall only clips, so smoke is dense right up to walls
  and floors in the rule and the picture, wherever they sit on the voxel
  grid: box levels, your own `Level`, voxelised levels and meshes.
- **Repository:** README and design notes for a general audience, the
  README's examples compiled as doc tests, CI for the core (three OSes,
  determinism hash, MSRV), the plugin (Linux) and the browser build.
- **The README's media** are recorded by the demo (`SMOKE_DEMO_SCRIPT=video`)
  on a real GPU and encoded with `tools/encode_clips.sh`, so they can be
  remade whenever the look changes. Only the film at the top is cut from
  other recordings (`tools/encode_film.sh`).
- **crates.io:** `smokescreen` and `bevy_smokescreen` 0.1.0 (2026-10-17),
  0.1.1 (2026-10-18, the performance work of two reviews) and 0.2.0
  (2026-10-29: volumetric smoke up to 86 % cheaper to draw on an Apple M4,
  a smaller API with serde and Reflect, and new simulation results, not in
  lockstep with 0.1), then `bevy_smokescreen` alone at 0.2.1 (2026-12-17:
  the first volumetric or faceted smoke comes into view without a hitch,
  and a `basic` example), and both at 0.2.2 (2026-12-26: fire and
  shockwaves, and blasts that clear more smoke). Tags `v0.1.0`, `v0.1.1`,
  `v0.2.0`, `v0.2.1` and `v0.2.2`; API docs on docs.rs.
- **Touch controls** for the browser demo: drag to look, a thumb stick to
  move, tap to shoot. Checked on an iPhone 15 Pro (Safari 26).

## Next

1. **Wind, growing smoke and fog.** One pull request each. Every part stays
   off unless a game asks for it, and has a switch of its own in the demo.
   - Wind is in. `VoxelObstacles::with_wind` works out how it goes round a
     level, and `Level::air` says so. V switches it in the demo.
   - Smoke that grows with it is in. It reaches further downwind, leaves smoke
     behind, and goes in at doors. Each smoke says for itself whether it does
     (`Smoke::with_wind_growth`), and N switches it in the demo. It hides more,
     1.7 times as much over its life in a wind of 4.5 m/s: playing it has to
     tell whether `WindGrowth`'s defaults are right. `CloudSpec` has a new
     field, so the next version is 0.3.
   - Drawing it for less: each growing cloud is sent to the GPU and baked anew
     every tick. Eight add 5.4 ms to a 1080p frame on an Apple M4, where eight
     that stay add 2.0, and 2.4 ms even out of view. The GPU could go over from
     one fill to the next by itself.
   - Fog: low banks that go round buildings and in at doors, as a plugin of
     its own, with smokes and fires standing in it rather than out of it.
2. **Real GPUs.** Done on an Apple M4 (Metal): the showcase, the README's
   clips, the `tiers` sweep with `tools/fairness.py`, and the `agreement`
   run with `tools/agreement.py`; the README has the GPU costs. Metal's GPU
   timestamp queries lose the device ("Cannot allocate sample buffer"), so
   on macOS the sweep times whole frames that wait for the GPU, and
   `budget` mode has no measurements to steer by. Still to do: NVIDIA, AMD
   and Intel GPUs (with timestamps), `budget` mode on a real GPU, and MSAA
   and TAA on and off with HDR and LDR cameras.
3. **Web demo.** It runs in Chrome 155 (WebGPU) on an Apple M4: every
   style, grenades, shooting and the dial, with no changes for WebGPU's
   limits. `.github/workflows/web.yml` builds it for pull requests and
   publishes `main` to <https://vagabondtech.github.io/smokescreen/>.
   It runs in Safari 26 on an iPhone 15 Pro too, touch controls included,
   now that its meshes have no UVs (Bevy 0.20's PBR shader keeps textures
   in `let`s, which Safari can't compile: report that to Bevy). Still to
   do: Firefox, Edge and Android, Safari on a Mac, other GPUs, and the
   click-to-look pointer lock with someone at the keyboard (tried only on
   a locked screen, where Chrome refuses it).
4. **CI for the Bevy crate on macOS and Windows** (only Linux checks it
   today), and the picture-against-rule check in CI on a software
   rasteriser (Mesa lavapipe runs on GitHub's Linux runners). The demo's
   captures draw offscreen now, so that needs no virtual display.

## Rules and looks

- **Walls thinner than a voxel.** Smoke stops at the middle of the first
  voxel such a wall reaches into, so up to 12 cm can stay clear in front of
  it and as much can show past it (15 cm with meshes, and with boxes less
  than 6 cm thick). Padding can't help without letting smoke past the wall.
  A fix: keep a distance to the wall per solid voxel next to the smoke, and
  clip samples to it, in the core and the shaders.
- **Meshes facing inwards, and single sheets.** A level mesh whose
  triangles face inwards (a room made of one box seen from inside) has no
  inside, nor has a vertical sheet, so smoke stops up to half a voxel short
  of them; and a single sheet facing up counts as ground, so up to a voxel
  of smoke can show under a raised floor made of one. And right between two
  voxels they block the one on the lower side, whichever way they look, so
  what goes off exactly on one can start past it. `from_triangles` could
  look at the nearest surface's facing near such meshes instead.
- **Faceted and crystal smoke against walls.** Their clip (the region
  distance) still crosses zero between the last open voxel and the first
  solid one, so their puffs can stop up to about a voxel short of walls.
  The same masked sampling would apply to the region channel (core,
  crystal sizing and the faceted shaders).

- **Faceted thin edges.** With the 0.8 m rule the faceted picture draws
  thin edges as solid smoke that the rule sees through (bots see a little
  more than players). Options: draw chords under the threshold see-through,
  or recommend `FacetRule::Chords` plus a lower threshold (it leaves out
  the blend between puffs, most of what it doesn't count). Crystal has the
  same trade-off unless its threshold is 0.
- **The exact faceted rule's precision.** Its trace places each surface
  crossing to about 5 mm (`MIN_STEP`). Against a reference trace in f64
  with steps down to 1e-7 m, a line's amount is off by 1.3–3.2 mm on
  average and by up to 2.2 cm, so `blocks_sight`'s 2 cm margin holds by
  experience (the tests' 730,000 random lines), not by proof. Measured on
  an Apple M4 for 0.2 and left out: placing each crossing to 1e-5 m (a
  secant guess, then a step just past it) cuts the average error a
  hundredfold but still misses slivers thinner than a step (up to 4.5 mm
  on a line), and costs 7–8 % on checks through fading clouds and 13–23 %
  on `occlusion`. Also searching every stretch a step jumps over brings
  the worst line to 0.3 mm, at 21–35 % and 36–46 %. A margin small enough
  to prove would also need steps that hold two crossings searched, and the
  wall clip's slope allowed for: trilinear between voxels, it changes up to
  about 1.8 times as fast as distance near corners. The margin itself
  matters little at 0.8 m: through faceted clouds, `blocks_sight` traces
  13.7 % of its checks with it and would trace 13.4 % without. When any
  contact blocks, a margin of 0 would halve them (23 % to 11 %).
- **`NoiseWithinRule::Filled`.** Its cost (about 12 % more than the default
  close up at the best step) could come down by adding up the baked light
  channels along the ray instead of working out the light at every sample,
  and the outline of a fading cloud's dome could be softer. Its leak at
  the two cheapest dial steps (a few pixels just inside the edge of what
  the rule blocks, up to 16 by more than 1 %) closed when it took the
  default's 5 % ray end and began its fill at 0.43 m of cloud instead of
  0.66 m.
- **The march's skip through empty space.** Where the filtered density is
  under 0.002, the volumetric march moves on at least a voxel, but a
  sample can read that little within a voxel of dense smoke (trilinear
  weights are small near a cell's far corner). So it can step over the
  start of a cloud's edge: drawn without its noise, the picture shows up
  to 10 % less than the rule counts through a grown cloud's edges. With
  the noise on, which erodes that thin smoke anyway, marching it changes
  nothing visible, and with `noise_within_rule` capped or filled, what it
  skips counts as cloud the noise took. Going back whenever a jump lands in smoke
  made the two agree to within 0.5 % but cost 12–17 % close up at the top
  two dial steps on an Apple M4; a cheaper way would be welcome.

## Performance

The README's tables come from `cargo bench -p smokescreen`. The weak spots:

- **A fire's frame time.** Close up a bomb's costs 1.0 ms on an Apple M4,
  one and a half times a smoke's, for about a second, and every fire in
  view adds its own. 0.4 ms of it is the march, 0.2 ms laying it over the
  scene, and 0.35 ms the passes themselves, with nothing to draw. With a
  smoke in view the march takes longer: 0.9 ms with one beside the fire,
  1.3 ms with one in front. Why isn't known. Leaving out the look through
  the smoke, or the reads of the scene's depth, changed nothing, nor did
  having the march wait for the smoke's composite. Marching the fire
  first, or both in one pass, is still to try.
- **Volumetric frame time.** Close up at the best step, the smoke now
  costs 0.75 ms on an Apple M4 (5.6 in 0.1.1): each smoke gets a dispatch
  of its own, the composite reads depth only where the smoke texels
  around a pixel disagree, and the march goes as coarse as where its rays
  actually see smoke allows (`SmokeCamera::measured_depth`). Inside a
  dense cloud that is long before the far side of its box, so close up
  every step marches at a quarter, and the dial saves little there (0.62–0.66
  ms at the three cheapest steps). Before the composite's shortcut, the composite was
  about 0.6 ms of the best step's 1.43 close up, and the march's floor at
  a quarter about 0.2. The composite's pass over the multisampled target
  (about 0.2 ms at any distance) is gone while nothing transparent is on
  screen, if exact edges are off (`SmokeCamera::exact_edges`): they need its
  samples. With something transparent, the composite could join Bevy's
  transparent pass instead of a pass of its own, if its upsample moved to
  a compute pass. The depth measurement comes
  back from the GPU a few frames late; a CPU estimate from the rule would
  be deterministic, and without the noise it sees nearly the same depths,
  but it would cost the CPU hundreds of lines per camera every frame.
  Tried on the M4 and dropped: a third fewer
  instructions in the sample loop (6–7 % slower), and the composite
  reading the march's depths at its resolution instead of the
  multisampled depth (no faster). Fewer texture reads didn't pay either.
  Skipping the noise where no noise value can leave smoke is exact, but
  its test before the noise read cost as much as the skipping saved
  halfway through the fade, and made a grown cloud 2–7 % slower. Reading
  density and the open mask in one fetch, and the lighting only where the
  noise leaves smoke, draws the same picture with 14–23 % fewer fetches
  and was no faster. Reading the lighting once per voxel's worth of
  samples was 2–6 % slower on a grown cloud, and once per four samples
  changed the cheapest steps by up to 87 levels. On GPUs where fetches
  set the pace, the same-picture version is the one to try first. Taking
  every second sample once a ray is mostly opaque saved only 2–4 % close
  up while a cloud is grown or blooming, too little to keep.

- **Faceted is experimental** in 0.2. It costs 20–40 times what a
  volumetric smoke costs to draw (13 times far away), and bullet tunnels
  make it about three times dearer again: one faceted smoke with 16
  tunnels takes about 83 ms close up at the best step on an Apple M4. At
  the dial's cheaper steps, tunnel mouths you can see right through come
  out a few pixels wider than at the best, so `tools/fairness.py` fails
  with tunnels. The label goes once tunnels cost less and every step
  draws them alike.

- **Many point lights.** Each point light within range of a volumetric
  smoke is worked out at every sample that holds smoke, with a density
  read halfway to the light for its shadow. So flashes cost more the more
  of them are lit at once: close up at the best step on an Apple M4, a
  grown cloud costs 1.44 ms without flashes, 1.67 with one muzzle flash
  and 2.65 with eight. Tried for 0.2 and left out: baking the lights into
  a volume per smoke every frame, read once per sample. It saves about
  1 ms with eight flashes but nothing with one, costs a little more far
  away, and turns the glow around your own muzzle flash into a soft wash,
  which 0.3 m voxels can't hold. Taking each light's shadow from the
  sample's own density instead is cheaper, but leaves an HE flash unlit,
  since it sits in the hole its blast clears. A game with big firefights
  in smoke might want baking as an option, or for flashes away from the
  camera only.

- **Thin clouds.** Halfway through the fade, volumetric checks cost 2.7×
  what they cost when grown (0.098 against 0.036 ms per 250 on an Apple
  M4): lines that never reach the threshold are integrated to the end. An
  upper bound per brick on the density left doesn't help: tried in the
  first performance review, it was correct but 2 to 4 m where the true
  amount was under 0.1 m, and it cost 15 % on every other check. The
  dissolve eats a cloud from the outside in, so unseen lines run through
  the thinning shell a voxel from dense voxels, and no bound coarser than a
  sample sees that. Samples a voxel apart (`Tuning::volume_steps`, the
  default since 0.2) made every check about a third cheaper, and skipping
  the samples whose eight voxels all have density 0 (about half of them,
  from a byte per cell) another 10–16 %; an integral per voxel would go
  further, and change results again. Integrating whole bricks of solid
  core at once would not pay: none of the bench's checks samples a brick
  that is solid core with the voxel around it, and at most 0.08 % of their
  samples lie in a cell that is. Grown lines reach the threshold in the
  shell, and halfway through the fade only the inner 3/8 of the fill
  distance is still solid core, which the lines the rule sees through
  miss. The faceted core rule behaves the same way.
- **`occlusion` under the exact faceted rule** traces every line to the
  end: 8.2 ms for the bench's 250 lines through four grown clouds on an
  Apple M4, about 33 µs a line, where `blocks_sight` settles most of them
  from chord bounds in 0.04 ms. `SmokeVision::transmittance` calls
  `occlusion`, so a game that asks it often through faceted smoke pays
  that; the chord rule costs 0.9 ms there.
- **The per-tick snapshot** of faceted and crystal clouds (every puff's
  position and size: 0.1 to 0.3 ms for 32 clouds) is computed for every
  cloud, whether or not a check comes near it. Compute a cloud's puffs on
  the first check that touches it.
- Faceted fills cost about 2.1× volumetric ones (0.26 s of ticks at the
  default budget). Since 0.2 the halo grows from the fill's open faces and
  the distance out of the region runs over the halo's box and one voxel
  around it, so the spread, which volumetric fills share, is the biggest
  part, and the distance into the region (over five voxels around the
  halo's box) comes next: about 0.15 ms of a 1.14 ms faceted fill on an
  Apple M4. Both distances in one pass over one array (a voxel steps from
  0 where its neighbour is on the other side) gives the very same values,
  but took 0.45 ms where the two took 0.30: the test per voxel keeps the
  loop from vectorising. One distance transform of the region's boundary
  instead of two would save about 0.07 ms more, but it changes results
  (each puff's room and the clip surface move by up to half a voxel near
  walls), so 0.2 leaves it out; an integer 3-4-5 chamfer and a narrow
  band around the fill would change results too. A server using
  `FacetRule::Core` could also skip the wall-clip stages if puff seeding
  stopped depending on the halo.
- Crystal clouds are thousands of entities. If entity overhead shows up in
  profiles, draw puffs with one instanced draw per cloud instead.
- Show a multi-threaded query pattern (a `View` is `Sync`).

## Features

- Physics adapters: `Level` for avian and rapier colliders, as optional
  features or small crates.
- A `render` feature (on by default), so a dedicated server built with
  the plugin leaves out the GPU code and Bevy's renderer.
- A wire format for `CloudShape`, if filling on the server and sending
  the result turns out to matter. Today clients fill from the `CloudSpec`.
- Dynamic obstacles (a door closing on a smoke): re-fill or patch the grid.
- Continuous emitters (today a long `grow_time` stands in for a vent).
- Lights: spot lights, several directional lights, shadowed point lights.
- Orthographic cameras.
- Mixed styles on screen: faceted is drawn before volumetric, so a
  volumetric smoke behind a faceted one still draws over it.
- Faceted puffs writing depth and casting shadows on the level (crystal
  already does both).
- An audio example using `SmokeVision::transmittance`.
