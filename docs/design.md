# How Smokescreen works

The README covers using the plugin; this is how it works inside, and why.

## Why this design

There are three realistic ways to draw space-filling smoke in Bevy:

| Approach | Strengths | Why not |
|---|---|---|
| Lit particle billboards (the traditional approach) | Cheap at a distance, simple | Overdraw explodes exactly when you're inside or behind the smoke. Can't respect walls or doorways. Bullet holes are faked. |
| Bevy's built-in `VolumetricFog` + `FogVolume` with a 3D density texture | No custom rendering | Each volume is its own **full-resolution** raymarch of `step_count` steps, per volumetric light. There's no reduced-resolution mode and no history. Cost scales with screen coverage × number of smokes × lights. |
| **Voxel flood fill + reduced-resolution raymarch (this crate, CS2-style)** | Cost is bounded by covered pixels at reduced resolution × steps, and the steps exit early in dense smoke. One pass covers all smokes. Interacts with geometry. Gameplay queries reuse the same data. | More code (it's written) |

The core trick is to put each piece of work where it runs the fewest times:

```
        once per map
┌──────────────────────────┐
│ 0. Voxelise the level    │
│ under 1 s, worker thread │
└────────────┬─────────────┘
             ↓ once per grenade                     only while changing           every frame, per camera
┌──────────────────────────┐   ┌────────────┐   ┌─────────────────────────┐   ┌──────────────────────────┐   ┌──────────────────────────┐
│ 1. Flood fill (core)     │ → │ 2. Light + │ → │ 3. Bake density + light │ → │ 4. Raymarch, low res,    │ → │ 5. Depth-aware upsample  │
│ ~0.2 ms a tick, 14 ticks │   │ upload     │   │ per voxel, compute      │   │ covered screen rect only │   │ + hardware blend         │
└──────────────────────────┘   └────────────┘   └─────────────────────────┘   └──────────────────────────┘   └──────────────────────────┘
```

The crystal style only shares steps 0 and 1: its puffs are ordinary meshes.

## 0. The level's voxels (once per map)

The fill asks the level about every voxel it might enter. The answers are worked out once, when the map loads, and kept as bits (`VoxelObstacles`), so each question is only a lookup. Made at the tuning's voxel size, they lie on the same lattice as every cloud's grid, so a fill gets the very answers the level itself would give. The light rays of section 2, and fires and shockwaves, go by the same voxels. There are three ways to make them:

- **From marked meshes.** The plugin waits until every mesh marked `SmokeObstacle` has loaded, voxelises their triangles on a worker thread (`src/obstacles.rs`, `VoxelObstacles::from_triangles`) and inserts the `SmokeLevel` resource. When a marked mesh is added, moved or removed, it makes the whole level again.
- **From anything else.** `VoxelObstacles::build` asks your own collision code about each voxel, and `from_level` asks any `Level`, such as a list of boxes.
- **From bytes.** `to_bytes` saves them and `from_bytes` reads them back. Multiplayer games voxelise once and ship the result, as every machine needs the same level to get the same clouds.

**Surfaces right between two voxels** are common in levels built on a grid, and of the two only the one behind it should be solid. If it's the one before it instead, passages come out narrower than they are, and what goes off exactly on a wall starts in the voxel behind the face, open but inside the wall. `from_triangles` looks for the boundaries between voxels a hundredth of a voxel up each axis from where they are. That gives a surface right on one to the voxel on its lower side, as it should for floors and for walls that look up an axis. For walls and ceilings that look down one, the boundary itself moves to a hundredth below, for the voxels on both sides of it, so no surface can fall between the two (`Boundaries` in `smokescreen/src/level.rs`).

It moves only where the middle of the voxel behind the surface is inside the wall. By a wall less than half a voxel thick both voxels stay solid. Going by the way the triangles face alone, all smoke popped within 10 cm of such a wall's other face started past the wall. (Up to 0.2.2 no boundary moved. In 30,000 random levels of up to five boxes with all faces between voxels, a quarter of the voxels right behind a face were open, and 3.8 million voxels of air solid. Now it's none and about 1,100, most of them where two boxes touch only along an edge.)

**Flat faces are compared with a boundary once,** not tested against the boxes of the two voxels at it. Where each box ends is worked out from its own middle, and rounding can leave a hair's breadth between the two. A surface that crosses the boundary is in one of them all the same, but a flat one can lie right in that gap, and be in neither. (Up to 0.2.2 that happened to one in twelve floors exactly 3 mm above a multiple of 30 cm, at 2.403 m for example, and smoke went straight through.) So `Flat` in `level.rs` gives a flat face's height in each column of voxels, and both voxels compare it with the same number. For flat faces the boundary is 1.1 % of a voxel off, so that rounding doesn't decide which of the two gets one exactly a hundredth off either.

They have to cover everywhere smoke can go: outside them is open air, without even a floor (or all solid, with `outside_is_solid`). A level of 256 × 32 × 256 m takes about 10 MB, and up to three times that with walls in it.

On one core of an Apple M4, at 0.3 m, `from_triangles` takes 0.07 s for hills 100 m square and 13 m high with 300,000 triangles, and 0.4 s for ones 256 m square with 1.1 million. Reading either back from bytes (2.3 and 14 MB) takes less than a millisecond. `from_level` over a `BoxObstacles` asks every box about every voxel, which is fine for a small level but not for a big one: in a region 8 m high, 176 boxes on 100 m take 0.4 s, and 1,471 on 256 m take 20 s, where the same boxes as triangles take 0.3 s. A browser gives Bevy no worker threads, so there the main thread does it in one go.

**Wind, if the game asks for it.** `VoxelObstacles::with_wind`, or `SmokePlugin::wind_round_obstacles` for marked meshes, works out which way the air goes everywhere in the level, and `Level::air` answers with it (`smokescreen/src/wind.rs`). Smoke that grows with the wind asks (section 1), and so can a game, for dust and leaves of its own.

![Streaks of air in the demo](wind.jpg)

*The demo's streaks of air, with the wind on (V). Left: it blows at the building and climbs its wall. Right: it blows along the building and bends round the pillar.*

It's a simple model of air, on cells of 2 × 2 × 2 voxels. As much comes out of each cell as goes into it, and at the edges of the level it blows as it does over open ground. A face between two cells is as open as the voxels on either side leave it, in quarters, so a thin wall or a narrow door counts for what it is. That's solved for a wind along x and for one along z, with conjugate gradients and a multigrid cycle before each step. Any other wind is a blend of the two, so turning it costs nothing. What's missing is what real air does close behind a wall, where it breaks away and turns about.

Cells start at every other voxel of the world, wherever the level's region does. Otherwise a door that moves at the far end of a map, and the region with it, would change the wind beside every wall: by more than a third of it at one point in a hundred.

How long that takes, on one core of an Apple M4 that was busy with other work too:

| Level | The test level | A town of hollow houses | One building full of rooms |
|---|---|---|---|
| 60 × 9 × 60 m | 37 ms, 12 steps | 45 ms, 18 steps | 65 ms, 27 steps |
| 120 × 18 × 120 m | 0.41 to 0.48 s, 14 steps | 0.56 s, 22 steps | 1.0 s, 40 steps |
| 256 × 32 × 256 m | | 3.8 s, 19 steps | 10.6 s, 40 steps |

It stops at 40 steps, done or not. In a building of rooms 160 m wide that leaves the wind 2 % off for 99 in 100 points, and 6 % at worst, compared with one solved to the end. While it works it needs about 70 bytes a cell, 0.7 GB for the largest of those levels. Of that it keeps 12, or 120 MB: six numbers in 16 bits each, in steps of 1/4096 of the wind, up to eight times that. Asking about a point takes 16 ns. Air gets 1.65 times as fast as the wind in the test level, and 7.3 times in a gap 60 cm wide in a wall 120 m long and 24 m high.

It wants some open ground round the buildings, and some sky above them. For 95 in 100 points among the buildings of the test level it was within 10 % of the wind with 1.2 m of ground round them, within 3 % with 6 m and within 0.5 % with 12 m. With 1.2 m of sky over the roof, which is what marked meshes get, it was off by about 8 % at head height by the same measure, and with 6 m by about 2 %. Right over the roof 1.2 m is too little: there the wind was 8 to 19 % off on average.

**The level comes before the smokes.** A cloud keeps the shape it filled with. Smokes and blasts wait while the first level is being made from marked meshes. Holding players back is up to the game: keep the loading screen up until `SmokeLevel` exists.

**When the map changes,** the old level stays in use until the new one is ready. A smoke that pops in between keeps the old map's walls, unless its fill is still running when the new level arrives: that fill starts over. The wind, if it's asked for, can take far longer than the voxels. So they don't wait for it, but for the first level's: once a mesh has moved, the new voxels go in with the wind there was, and the new one follows (`WindBuild` in `src/obstacles.rs`). So remove `SmokeLevel` along with the old map, and let nobody in, and no smoke pop, until it exists again. When a marked mesh moves in play, smokes that pop while the level is made again meet it where it was.

## 1. Flood fill (`smokescreen`, a little each tick)

A Dijkstra expansion runs over a 48×24×48 grid of 0.3 m voxels (14 × 7 × 14 m) around the source. It uses the 26-neighbourhood with Euclidean step lengths, so the cloud is round in the open and follows geodesic paths around corners. Diagonal moves are rejected if they would squeeze between two walls.

It stops after `volume / voxel³` voxels, about 3,300 for the default 90 m³. A smoke in a corridor therefore runs further than one in the open, as in CS2. For comparison, community reverse-engineering puts CS2's grid at 32³ cells of 20 units (roughly 0.5 m); 0.3 m here gives crisper walls and doorways for about 1.7× the voxels.

Shape controls:
- Moving up costs 1.4× and moving down 0.9×, so the cloud is a wide dome that pours off ledges.
- Low-frequency noise on the step costs makes the outline lumpy.
- A line source starts the voxels along the line at distance 0 (a wall); a box source starts each voxel in the box as far out as it lies across it, so a fog bank fills from the middle and feathers at the edges.

Each voxel stores **when** the smoke reaches it (normalised distance), not whether it's filled. The GPU animates the growth front from that value, so nothing is re-uploaded while the smoke blooms.

The fill also records which voxels the level says are solid; it asks about every neighbour of every filled voxel. Solid voxels hold no smoke, so plain trilinear filtering would fade the smoke out over the last voxel before every wall and floor: a see-through layer up to a voxel and a half deep along every surface, which the noise then frayed to nothing. Instead, every sample averages only the open voxels around it (in the core, `Grid::sample_distance` for distances and `VolumeField::density` for densities; on the GPU, filtered density divided by a filtered open mask). Smoke pressed against a wall stays as dense as the smoke in front of it, right up to the middle of the first solid voxel, in the rule and the picture alike.

A voxel counts as solid once a wall reaches a little way into it (3 cm with `BoxObstacles`, so that walls that only graze a voxel don't narrow a doorway), so on its own that would stop the smoke at the middle of a voxel the wall only clips: up to 12 cm short of the wall, a see-through layer along it. The fill therefore pads such voxels. After the spread it asks the level whether the centre of each solid voxel next to the smoke is inside the wall (`Level::is_inside`). A *clipped* voxel, whose centre is open air, takes the smallest fill distance of the filled voxels beside it (and then, for the edges and corners where walls meet floors, of padded ones, towards the inside of the wall only), and samples treat it as open (`occupancy::PADDED`). The smoke then reaches into the wall, where it is hidden.

Those 3 cm need care with thin walls. Two neighbouring voxels leave 6 cm between them that neither looks at, and a wall or floor thinner than that can lie right there. So along each axis `BoxObstacles` counts the voxel that holds a box's middle as solid too: however thin a box is, it blocks at least one layer of voxels. (Up to 0.2.2 it didn't, and smoke went straight through a 5 cm floor at a height of 3.00 m, but not through one at 3.10 m.) A level of your own that tests less than the whole voxel needs the same. `from_triangles` has no such gap, as it counts every voxel a triangle passes through.

Padding must never let smoke show past a wall. Samples near a padded voxel read its 26 neighbours, so it is padded only if they are all on the smoke's side: inside the wall, filled or clipped, or open air the smoke could reach without crossing a wall, by face steps through open voxels within the 3×3×3 block, from the filled ones (around the edge of a door frame, say). And none may be a clipped voxel that itself has open air beside it the smoke can't reach: across a thin wall that leans, a filled voxel can touch one along an edge while its centre is past the wall. Air past a wall thinner than a voxel fails these tests, so against thin walls the smoke still stops at the middle of the first solid voxel: up to 12 cm can stay clear in front of such a wall (15 cm if it's a mesh, or a box thinner than 6 cm), and as much can show past it, as before (`smokescreen/tests/walls.rs` checks walls at several angles and leaning over a floor; a sweep of 1,500 thin walls at random angles found none with more smoke past it than before). Walls at least a voxel thick are filled right up to wherever they sit on the lattice, and so are floors and the edges where they meet walls.

A level made of surfaces (meshes voxelised by `VoxelObstacles::from_triangles`) is hollow inside, which would look like open air past a thin wall. So the voxels beside its surfaces get winding numbers, counted as signed crossings down the up axis along each column of voxel centres: a voxel whose centre is inside a mesh facing outwards is inside for `is_inside` even when no surface passes through it, and the fill treats such *hollow* voxels next to padded ones as solid. Overlapping meshes (a wall sunk into a floor) add up and sheets facing both ways cancel out. A single sheet facing up counts as solid underneath, as terrain or a ground plane is; a vertical sheet with nothing behind it (a partition made of a plane) has no inside, nor has a mesh facing inwards, so smoke stops short of those as before rather than leak.

A grenade's smoke starts from the voxel it lies in, or from the one above if a floor reaches into that, as it mostly does. Right against a wall both can be solid. Then the fill looks for the best open voxel up to three away, in this order:

1. The nearest one right beside the grenade's own that is outside the walls. By the distance to the voxel's box, that's on the grenade's side of the wall, unless the wall is thinner than half a voxel or leans over it.
2. The nearest one with nothing solid beside it, up to two voxels away. This is for rooms under a terrain, where everything counts as inside, the air as well as the walls. Past a bunker's front wall lies air that counts as outside, so this comes before the next.
3. The nearest one outside the walls, further away: the way out of a gap too narrow to have an open voxel, as between a crate and a wall.
4. The nearest one with nothing solid beside it, further away, and last any other: the hollow of a wall, where nobody would see the smoke, or a narrow passage under a terrain.

Voxels lower than the grenade's come after all others, as under a thin floor lies the room below. What's outside goes by the same marks as above, and the level is asked only about open voxels beside solid ones, all that a `VoxelObstacles` knows. (Up to 0.2.2 the smoke started from the first open one of the 26 voxels around, in a fixed order. More than half of the smokes popped 5–10 cm from a wall or crate made of a mesh came out past it or inside it.)

Some still start in the wrong place. By a wall 10 cm thick, up to 2 % of those popped 5–10 cm off it start past it, and by one of 5 cm 10–17 %. Under a ceiling, or a wall that leans over the grenade, the voxel above can already be past it. And under a terrain a passage less than four voxels wide looks just like the hollow of a wall. So where one 80 cm wide ends at a bunker's front wall, most smokes popped within 20 cm of that wall start outside. Up to 0.2.2 about 30 % did: that is the price of finding the way out of gaps, which are far more common.

A little under the ground it's the other way round: the voxel the smoke popped in is open and the one above solid, since a terrain, or a floor or crate made of a mesh, is only its surface here. Up to 0.2.2 the smoke started down there. Popped 5–10 cm under a flat terrain, 24 % of the clouds had a tenth or more of their smoke below it, at 10–20 cm 48 % and at 20–30 cm 82 %. Right under a low ceiling the two voxels are the same, and there the smoke must stay. So the fill asks whether the grenade's voxel is inside. If it is, the smoke starts from the nearest of the nine voxels two layers up that is open and outside, right above the surface. With none, it starts where it popped, as in a cellar, where all the air counts as inside. That leaves no such cloud under a flat terrain, down to 30 cm, and at most 1 % under slopes, hills, crates and floors at least 40 cm thick. Deeper, a quarter are still lost (at 30–45 cm): looking further up would take smoke out of cellars.

It can't tell a thin roof from the ground, though. Where a cellar's roof is at most 20 cm thick and the terrain lies right on it, smoke popped 10–20 cm under the ceiling starts outside the cellar in 88–100 % of the cases (48 % before), at 20–30 cm in 46–77 % (18 %) and at 30–45 cm in 14–44 % (none). Two voxels under the ceiling, 60 cm, it always stays in. From 30 cm of roof and soil together nothing changes.

A smoke wall starts like a row of grenades: at every point along its line, from the voxel the point lies in, from the one above, or from above the ground if it runs a little under that. A point where three voxels on top of each other are solid, its own first, is in a wall and starts nothing, so a line that ends in a thin wall starts no smoke past it. Where only two are, as on a steep slope or in a low crate, the point looks for the best voxel around, in the order above. So does every point if all of them are in a wall, as along the foot of one. (Up to 0.2.2 a line took only the voxels it lay in, and a floor mostly reaches into those: of the smoke walls 3 cm above floors at random heights, 81–90 % gave no smoke at all.) A line that leaves the foot of a wall at a few degrees starts only where it has got clear of the wall: at 2°, 6–12 % of those 4–8 m long cover less than nine tenths of their length.

`VoxelObstacles::from_level` asks its source both questions, at the very points a fill asks them (both compute a voxel's centre from its lattice index), so voxelised levels give exactly the source's clouds. Padding costs about 7% more fill work in a level full of walls off the lattice (instruction counts) and nothing for faceted and crystal clouds, whose puffs are clipped by the fill's region instead.

The fill is a state machine that can stop after any small step and pick up where it left off, which is how it keeps to a per-tick budget (`Config::fill_budget`, work units of about 10 ns). A piece of work too big to split waits for the start of the next tick rather than overrunning this one. If a fill would still be running when its cloud starts, the budget grows to spread the rest evenly over the ticks left. The finished cloud is the same however the work was split.

Faceted and crystal clouds add a halo, two distance transforms, puff seeding and binning to the same state machine. The halo is the space past the fill that puffs may bulge into: free space within the overhang plus 0.2 m of it (0.65 m, about two voxels), by the same steps as the spread but plain Euclidean lengths. It grows from the filled voxels with an open face, through a queue rather than a heap: a filled voxel whose six face neighbours are all filled reaches nothing sooner than they do. The region (the fill and its halo) is stored as a signed distance, two chamfer transforms: the distance in, over the halo's box and the voxels as far around it as the encoding reaches (`REGION_RANGE`), and the distance out, over the halo's box and one voxel around it, which holds every region voxel's nearest outside voxel. Crystal puffs are sized at seeding so that, at their biggest and in any orientation, they stay inside the space the fill may occupy: they are never clipped when drawn, so they must never poke through a wall.

### Smoke that grows with the wind

Off unless a smoke asks for it (`CloudSpec::wind_growth`, volumetric clouds only). The code is in `smokescreen/src/downwind.rs`.

![The same smoke at four times after it popped, in three rows: in the first it stays where it is, in the other two it grows to the left with the wind, past a pillar, and clears from the doorway](growing.jpg)

*One smoke in a wind of 4.5 m/s. In the first row it stays, in the last it grows as by default, and in the middle with `share` 0.1, `ahead` 4 and `stays` 10.*

**The smoke itself is never moved.** 24 points of the grenade's fill are. Each goes with the air at its own place (`Level::air`), at 15 % of its speed, along walls rather than into them, and keeps its distance from the others. Once a second the cloud is filled again, from where the points are and from everywhere they have been lately: where they were 14 seconds ago hardly any smoke is left. A step downwind costs less than one to the side, so the cloud reaches ahead of the points by as far as the smoke goes in 8 seconds. Those three numbers are `WindGrowth`'s. Each of these is a fill like any other, so it goes round corners and in at doors, never through a wall, and padding, bricks and sample cells work as they do for a grenade's.

**A smoke wall or a box** has more points, or it would fall apart. A wall has more along its line before the other 23: 5 to 8 for one of 6 m, 9 to 16 for one of 12 m. With a grenade's 24, one of 11 m or more had gaps after two seconds. In a box smoke starts ever later towards the sides, and 24 points lost those: it got a metre shorter at either end as it started to grow. So it has up to 63, out to its sides, and each also has some of the smoke between it and the next ones. Now one of 8 × 3 × 8 m hides 3.9 to 4.4 m either side of its middle while it grows, where one that stays hides 4.3.

**In between** the cloud goes over from one fill to the next, tick by tick (`Between`). In each voxel the distance goes from the one fill's to the other's. A front that has got a voxel further is then part of the way there, where fading the one cloud out and the other in would show both.

**A cloud at a tick needs the grenade's fill and the two around that tick,** and none of those before. Where the points have been follows from the grenade's fill, the level and the winds since. So a late joiner, a replay that jumps and a server that rewinds all find the same cloud. Hearing of one ten seconds late takes 5.5 ms on an Apple M4, and 0.5 ms for a cloud that stays.

**The next fill is worked on a little every tick,** points and all, and comes out the same however that's split. For that it has to know its wind in time: fill n goes by the winds up to the tick of fill n − 2. So a change of the wind shows in the cloud one to two seconds later. For its first second a cloud only blooms, and a grenade takes no more work when it pops than any other. In the test level a tick asks the level at most 2,500 questions for a grenade's cloud that grows, and 1,300 for one that stays.

**In calm air** the points stay where they are. Then the cloud is its grenade's fill, at no more cost, and so is one in a closed room. Only its light can fall a little differently at the edge of a wall's shadow: rays are cast from every second voxel, and its grid starts at another one.

**A blast** clears the smoke that was there when it went off, and leaves no hole in what only gets there later. The wind closes its hole from the windward side: the lee edge stays where the blast left it.

**When the level changes** the cloud goes by the new one from its next fill on. It goes in at a door that has opened, and no further through one that has shut. What's already past it stays until it clears.

**It hides more than a smoke that stays,** which is the point of it and the thing to watch. This is how long the stretch is that one hides in the open, 1.5 m up and seen from the side, in metres times seconds over its life, against one that stays (the average of 12 seeds):

| `WindGrowth` | 2 m/s | 4.5 m/s | 8 m/s |
|---|---|---|---|
| the default (`share` 0.15, `ahead` 8, `stays` 14) | 1.3 × | 1.7 × | 1.9 × |
| `share` 0.1, `ahead` 4, `stays` 10 | 1.1 × | 1.3 × | 1.6 × |
| `share` 0.1, `ahead` 2, `stays` 8 | 1.05 × | 1.2 × | 1.45 × |

At its longest, after 12 seconds in 4.5 m/s, the default hides 12.3 m where one that stays hides 6.2 m. The place it was thrown at is clear again after 13 seconds instead of 17.

**What it costs** is mostly the drawing: see section 2, and "Cost and memory".

## 2. Lighting and upload (volumetric and faceted, once per grenade)

Once a fill is done, `bevy_smokescreen` works out per voxel whether the level hides the sun (one ray) and the sky (six rays). It casts them from every second voxel along each axis, and from those with none of these beside them: in a gap a voxel wide, every second voxel can lie in the walls. The others take the average of the light around them. That is what makes indoor smoke darker. It takes about 1 ms on an Apple M4 (3 ms for a faceted cloud, whose puffs reach further), on the async compute pool, and the cloud is drawn fully lit until the result arrives, usually a frame later. It is worked out once per cloud, so a smoke that stands while the sun moves keeps the level's shade from when it popped; its own shading follows the sun (section 3).

A cloud that grows with the wind has this done for each of its fills, before that fill shows (1.5 to 2.3 ms each, once a second). At a tick the light in a voxel lies between the two fills', as its distance does, and where only one of them reaches it's that one's (`Between::light`). So a cloud that gets in at a door is dark in there from the start.

No light may come through a wall. A solid voxel has none of its own, and what it could take from the voxels around it is a mix of both sides' in a wall a voxel thick. Up to 0.2.2 every sample by a wall read that mix, which drew a bright strip along the shaded side and a dark one along the sunlit side. Now volumetric smoke takes its light from the open voxels only, as it does its density: the bake (section 3) clears the solid ones, and the march divides by the share of open ones. That is exact for walls at least a voxel thick. Where a thinner wall's face lies past the middle of its voxel, samples in front of it read the voxels behind it, for light as for density, so some still comes through: 0.26 of the sun on average by a wall of 10 cm (it was 0.42), and 0.06 by one of 20 cm (0.34). Faceted puffs are lit without the open mask, from points that can lie up to a voxel deep in a wall. For them each solid voxel has the light of the open ones beside it, and one deeper in the wall that of the solid ones before it. At the face of a wall two voxels thick that is right, and at one a voxel thick 0.13 of the sun comes through on average (it was 0.34).

The grid is 48×24×48 RGBA8 (distance, sun visibility, sky visibility, wall clip), 221 KB, plus an R8 open mask (55 KB). They go into one slot of 3D texture atlases with up to 32 slots. Each slot keeps an empty border, so trilinear filtering never bleeds into the neighbouring slot.

A cloud that grows with the wind needs more room, 64×24×64, and is another shape every tick, so its 490 KB are sent anew every tick too. All slots are the same size. Once there's a wind, or else as the first such cloud pops, the atlases are made anew with larger ones, and the smokes there are move along. That takes one long frame, some 15 ms on an Apple M4, which is why `SmokeWind`'s docs ask for the first one while the level loads. They stay that size. A smaller grid lies in the corner of its slot and its last voxels are repeated over the rest, so a sample from past its edge reads what it always did. In the larger atlases coordinates round differently, which moved fewer than 0.1 % of the pixels in the demo's captures, nearly all by a single level of 255. Without a wind nothing changed at all.

## 3. Bake (GPU compute, only for slots that changed)

**Density pass:** per voxel, apply the growth front, the dissolve and every open hole in the core's snapshot (the plugin has room for 512 across all smokes: 16, the default per cloud, for each of 32). This is the only place holes are evaluated, so a spray of 16 bullet tunnels costs 16 capsule tests per voxel once per frame, instead of per pixel per step. Per-sample hole evaluation is what makes naive implementations slow.

The rule works out density in the same order: density per voxel first, then interpolated between voxels. Each tick the core takes the density of every fill-distance byte once (`DensityTable`, kept while a cloud's growth and dissolve stay the same) and samples interpolate those values over the open voxels, as the sampler interpolates the baked densities. Interpolating distances and then taking the density gives a different answer wherever the density curve bends, most at a cloud's edge, where the picture drew up to six times the smoke such a rule counted. Holes differ: the rule applies them at each sample, exactly, and the bake at each voxel's centre, so the picture's tunnels are smoothed over a voxel.

Along a line, the rule adds up those samples a voxel apart (the midpoint rule; `Tuning::volume_steps`). Samples half a voxel apart, the setting until 0.2, cost about 1.5 times as much for a little more precision. Against samples 1/64 of a voxel apart, over 8,600 random lines through smoke on open ground and in a level with walls, bullets and explosions, a voxel apart the median line is within 0.1 % (0.03 % at half a voxel), the 99th percentile of lines through at least 0.1 m of cloud within 13–17 % (8–9 %), and the rule counts 0.2–0.8 % less cloud on average. 0.31 % of the lines get a different answer from the fine count's (0.19 %), every one within 10 cm of the threshold. The largest errors are on lines that cross a wall or the ground, where the density stops at the middle of the first solid voxel: each crossing can be off by up to half a step of full-density cloud (0.15 m a voxel apart, 0.075 m half a voxel apart).

The rule skips what can't hold smoke without changing an answer: the parts of a line outside the box of voxels that still have density (past the growth front, or eaten by the fade), the 4³ bricks none of whose voxels do, and every sample whose eight voxels all have density 0. A byte per cell of eight voxels tells that last case (`Grid::sample_cells`, built by the fill within its budget: it holds their smallest fill distance, or 0 next to a wall, where the sample takes the open-voxel average): about half the samples left on the bench's lines read nothing, the run-up to a cloud's edge inside bricks that aren't skipped whole and, in the fade, the shell the fade has eaten.

**Lighting pass:** per voxel, march 10 growing steps towards the sun and 6 upwards through the smoke. It stores single-scattered sun, a multiple-scattering approximation (Wrenninge-style octaves) and ambient occlusion.

Lighting therefore costs per **voxel**, not per **pixel × raymarch step × light step**. For a smoke covering a good part of a 1080p screen that is tens of times fewer samples than marching shadow rays from every pixel.

A smoke is baked again only when something the bake reads of it differs from the last time: its growth, its fade, its density, its holes or the sun. So one that is fully grown and untouched costs nothing here, and one drawn after a jump in time (in a replay, or once a client has caught up) is baked as it is at the tick it lands on. While the sun moves, every smoke is baked again for each quarter of a degree of it: about once a second with a 20-minute day. In a smoke that is changing, a voxel whose neighbours all lie outside the box the smoke occupies at this tick (`CloudState::active`) is cleared instead of lit: no sample that reads it holds smoke, so its lighting is never seen. While a cloud blooms or fades that is most of its grid.

## 4. Raymarch (GPU compute, reduced resolution)

- **Screen rectangle:** the CPU projects the box each smoke occupies at this tick (`CloudState::active`: the voxels before the growth front and not yet eaten by the fade, padded by the voxel a sample reads around it) and dispatches only the rectangle they cover. A box that reaches behind the camera is cut off at the camera's plane first, so a smoke beside the player takes only the part of the screen it reaches into, or nothing; only a camera inside the box marches the whole screen. While a smoke blooms and fades that box is much smaller than the smoke's whole grid. Distant smokes cost a few thousand rays, and no smoke on screen means no passes at all.
- **Ray setup:** each ray intersects every smoke's whole box (ALU only) and marches front to back only inside those intervals, clamped to the scene depth (with MSAA, that of a pixel's farthest sample: see the composite). Gaps between smokes are jumped over. A ray's samples lie on a sequence fixed by the ray alone, `t_k = u0·r^k − 1/g` with `u0 = jitter·b + 1/g` and `r = 1 + b·g` (`b` the step near the camera, `g` its growth per metre): the step `b·(1 + t·g)` started at the camera rather than at a smoke's box. The first sample at or past any distance is then one logarithm away, so a ray starts where it enters the box the smoke occupies at this tick, without any sample moving as that box changes tick by tick, and empty samples skip a voxel at a time along the same sequence. Skipped samples count against the step budget as they did, so a tier reaches as far as it did. (Jumping the 4³ bricks the rule skips was tried as well and cost more than it saved on an Apple M4: the lookups outweigh the iterations in a loop that runs in lockstep.)
- **A dispatch per group of smokes:** smokes whose screen rectangles come within three smoke-buffer texels and two pixels of each other, directly or through others, form a group, and groups merge until no two groups' bounding rectangles come that close. Each group gets a dispatch of its own over its own rectangle, so no ray in it meets another group's smoke. A smoke on its own gets a kernel compiled for one smoke (`SINGLE_SMOKE`). It keeps none of the per-ray intervals the general kernel collects, and its smoke's slot is the same for the whole dispatch, so the smoke's data stays out of the per-ray registers. A ray takes the same one-smoke path either way, so the picture is the same. On an Apple M4 this made the best step 27–29 % cheaper close up when it came in, and 27–32 % with `noise_within_rule` set. A group of smokes gets the general kernel, which adds up the smokes a ray crosses, with room in its per-ray arrays for 8 smokes (`RAY_SMOKES_8`) wherever no point on screen lies in more than 8 of the group's rectangles (a ray meets only smokes whose rectangle holds its pixel), and for all 32 slots otherwise. The overlapping path reads those arrays at every sample: with the short ones, and the light code left out, two grenades overlapping on screen took 40 % less time close up at the best step when they came in, and 42 % less at mid-range. With the measured depth (see The performance dial) and the composite's shortcut (section 5), both newer, the two now take 1.08 ms close up and 0.70 at mid-range, and one alone 0.75 and 0.32. Kernels for smokes that no point light reaches leave the point-light code out (`NO_POINT_LIGHTS`). The march is short of registers rather than of arithmetic: for one smoke the arrays cost 11 %, the unused light code 8 % once the arrays were gone (nothing while they were there), and taking a third of the instructions out of the sample loop (constants folded per smoke, coordinates advanced along the ray) made it 6–7 % slower; with two smokes the short arrays alone saved 32–39 % close up at the top four steps, and leaving the light code out 4–11 % more. These kernels compile on first use, for the noise mode and MSAA the camera uses; until they are ready, and for groups with more than 8 smokes on one pixel, the general kernel with room for every slot draws, the same picture.
- **Per step:** one fetch of the baked volume (density + all lighting), one of the open mask (density and light are divided by it, see above), plus one or two fetches of a tiling 64³ noise texture. The noise carves the coarse voxels into billows and wisps, and drifts with `SmokeSettings::wind` on the simulation's clock (the drawn tick, plus `SmokeClock::draw_fraction` between ticks), not the machine's, so players who draw the same tick see the same billows; with `SmokeSettings::noise_within_rule` set to `Capped`, a ray stops fetching it once it has taken all the cloud it may (see "The picture against the rule"). The second noise fetch only happens on thin edges.
- **Point lights:** up to eight a frame, the brightest of those whose range reaches both a smoke and a camera's view (Bevy's own test for point lights, read after it runs). Each sample within a light's range adds that light's share, dimmed by one coarse-density sample halfway to the light, so a flash inside a thin cloud lights a glowing pocket, and one deep inside a grown cloud barely reaches its surface. That costs every sample in range: on an Apple M4, close up at the best step, one muzzle flash in a grown cloud costs about 12 % more (0.74 → 0.83 ms) and eight 1.8 times as much (1.33 ms); halfway through the fade one costs next to nothing and eight 1.3–1.6 times as much. A smoke no light reaches uses the kernel without the light code. Baking the lights into a volume per smoke instead was tried for 0.2 and left out: the ROADMAP's "Many point lights" has why.
- **Early exits:**
  - stop once less than 5 % of the scene shows through (1 % with `NoiseWithinRule::Capped`, whose budget is worked out from it) and draw the ray opaque, taking the light it would still have gathered to be like what it has, so inside dense smoke a ray ends within about half a metre. Stopping at 5 % instead of 1 % made the best step 8–9 % cheaper close up on an Apple M4 while a cloud is grown or blooming, and changes a pixel by at most 6 levels out of 255. Skipping the noise once a ray is nearly opaque, the other way to save there, cost 6–8 % more instead: a group of rays in lockstep keeps the pace of its rays through thin smoke, which never get that far, and the test in every sample costs on its own;
  - skip a voxel at a time through empty space;
  - lengthen steps with distance;
  - take a fast path with the smoke's data hoisted out of the loop when a ray crosses only one smoke (the single-smoke kernel's only path).
- **Jitter and integration:** the start of each ray is jittered with interleaved gradient noise. Integration uses Hillaire's energy-conserving formula.
- **The last step:** a ray stops between two samples, at the scene or where it leaves its smoke's box, and its last sample stands for the stretch up to half a step past that point, the same for every ray. Each sample used to stand for a whole step, so how far the last one reached past a surface inside the smoke, from nothing to a whole step, followed the jitter. The jitter's pattern then showed on such surfaces, in bands a smoke texel wide: 4 pixels at a quarter resolution, a fine diagonal grain at a half. Half a step is what that came to on average, so the smoke keeps its weight in front of surfaces. Stopping exactly at the surface removed the bands too, but at the cheapest steps with `noise_within_rule` set it let a few pixels the rule blocks show through: at a quarter resolution a texel's ray stops at one pixel's depth, and the overshoot had covered the deeper surfaces of the pixels around it.

## 5. Composite (full resolution, scissored)

For each pixel, the composite reads the 2×2 smoke texels. If all four are clear it discards before touching depth, which is most pixels. If they agree within 0.03 in every channel, any blend of them agrees too, so no depth weights could move the pixel by more: it blends them by position alone, again without reading depth. Close up at the best dial step that is about four pixels in five, and on an Apple M4 at 1080p it saved 0.25 of the 0.33 ms the depth reads cost there; no pixel of the demo's sweep changed by more than 5 levels out of 255. Past the medium dial step's 0.11 m the tolerance grows with the march's step, to 0.071 at the cheapest step's 0.26 m: longer steps leave neighbouring texels noisier, and at 0.03 the cheapest steps read depth for most pixels (71 % close up), which made them cost more than the best step there. At the best dial step, which marches every pixel unless the smoke is close, a pixel's own texel was marched against its own depth, so the composite takes that texel alone and reads no depth.

Otherwise it weights them by bilinear position and by depth similarity to the full-resolution depth, so smoke doesn't bleed across the silhouette of a crate in front of it. The fixed-function blender applies `scene × transmittance + light`, so the scene is never copied.

**Edges with MSAA:** a pixel on the edge of something in front of a smoke holds some of what's behind the smoke too, in depth samples of their own, but the march has one ray for the pixel, or for several. So every pass that draws smoke or fire goes as far as the farthest sample (`farthest_depth` in `smoke_common.wesl`). They used to go by the first. Where that one lay on the thing in front, no smoke was drawn, and what's behind it showed in the rest of the pixel: a broken line along the edges of things in front of a smoke. In a test scene with a post, a crate, a pole and a wire in front of a smoke and a bright wall behind it, the wall showed in 17–26 % of the edge pixels with 4 samples for volumetric smoke, 33 % for faceted smoke and 21 % for a fire in the smoke's place, and up to 75 % of it showed in them. With 2 samples it was 37–59 %, and up to 50 %. Now it shows in none, but for a few pixels of faceted smoke right at its own outline, where the wall is rightly seen past it. On ground seen at a slant, the farthest sample lies up to half a pixel further along it, so the foot of a smoke reaches as much lower. Shockwaves bend the picture rather than cover it, and still go by the first sample: by the farthest, they would bend the edges of things in front of them away.

**Exact edges:** the smoke then goes only onto those of a pixel's samples that lie behind where it begins (`SmokeCamera::exact_edges`, on by default). Laid over the whole pixel, up to a pixel of it covers the edges of everything in front of it, and thin things vanish. This is how much of their contrast things in front of a volumetric smoke keep, with 4 samples at 1920×1080:

| | By the first sample, as in 0.2.2 | By the farthest, whole pixels | Exact edges |
|---|---|---|---|
| A mesh fence, wires 0.6 pixels wide, high | 36 % | 0.5 % | 100 % |
| An aerial, 1.1 pixels, high | 47 % | 18 % | 96 % |
| Bars, 2.6 pixels, high | 92 % | 87 % | 100 % |
| The fence at the cheapest dial step | 23 % | 0 % | 100 % |
| The aerial at the cheapest step | 25 % | 9 % | 100 % |
| The bars at the cheapest step | 32 % | 32 % | 100 % |

That's to within 4 %, as the smoke differs a little from one picture to the next. Faceted smoke and fires gain as much. It makes no difference whether a fence is a mesh or cut out of a texture (`AlphaMode::Mask`, `AlphaMode::AlphaToCoverage`).

- **Where a smoke begins:** each ray of the march writes down how far off the scene is that it was marched up to, and the start of the step in which its smoke first hides 5 % of it. A ray whose smoke never hides that much begins at its last sample. It has to be so early because of things inside a smoke: one that stands before the beginning gets no smoke at its edges, but the smoke there is before it everywhere else, so a later beginning would draw an outline round it. Fires write down the same. Faceted smoke begins at the surface its ray met.
- **Which samples get it:** those as far off as the nearest beginning of the four rays around the pixel, or farther. So do all on the same surface as the farthest one (within 3 % of its distance), as the colour is that of the smoke up to there: where smoke thins out over the ground, only the colour knows how. That comes down to one depth for each pixel.
- **Two ways to keep off the others**, which draw the same picture, byte for byte. On Metal the shader writes a sample mask. Everywhere else it writes that depth, and the depth test does the rest. The mask is the cheaper one on an Apple M4, by 0.2 ms a frame at 1080p and 0.8 ms at 4K, as the depth test has the multisampled depth loaded and stored. But for Vulkan, wgpu 30 writes the mask in a form the standard forbids ([wgpu#7311](https://github.com/gfx-rs/wgpu/issues/7311)). OpenGL offers neither: there the smoke covers whole pixels.
- **The cost** is that of a pass over the multisampled texture (below) whenever a smoke or a fire is in view, and of two with both: on an Apple M4, each about 0.3 ms a frame at 1080p and 0.9 ms at 4K, at any distance and dial step. With something transparent in view that pass is due anyway, and exact edges add 0.1 ms at most. Reading where the smoke begins for every pixel would cost another 0.6 ms close up at 4K. But there most rays are opaque, and those bring it along in place of the scene's share, which is 0 for them.
- **What it can't do:** a pixel has one colour of smoke. So things thinner than about a pixel still vanish *inside* a smoke, or between two, where the smoke behind them is dense.

With `exact_edges` off, the smoke covers whole pixels. Going by the farthest sample costs nothing measurable at 1080p on an Apple M4. Close up at 4K it's 0.07 ms a frame for volumetric smoke, and 0.3 to 0.8 ms for faceted smoke, 0.7 % of the frame time there.

This runs after the opaque (and transmissive) pass and before the transparent pass. With MSAA, it draws into the multisampled texture: exact edges need its samples, and when the camera has something transparent to draw, Bevy's transparent pass continues from it. With exact edges off and nothing transparent in view, Bevy skips that pass, and the smoke draws straight into the resolved image. A pass over the multisampled texture loads, stores and resolves all of it, whatever the smoke's size: about 0.2 ms a frame at 1080p on an Apple M4, which is most of the composite's cost at mid-range and far away. The blend is linear, so without exact edges the picture is the same either way, to within rounding. The faceted look's full-resolution passes draw onto the scene the same way. Transparent things in front of a smoke draw over it, as they should, and TAA, bloom and tonemapping treat the smoke like the rest of the image. But the smoke writes no depth, so alpha-blended things behind it or inside it draw over it too, at full strength: a tracer or a muzzle-flash sprite behind a smoke shows through. Opaque and alpha-masked objects are drawn before the smoke, which hides them; crystal puffs are opaque meshes, so they hide what is behind them. A first-person weapon is opaque, so it needs its own camera (see `examples/viewmodel.rs`).

**Compiled before there is any smoke:** this pass, and the faceted look's two passes over the scene, are compiled on a camera's first frame, for both of their targets (with exact edges there is only the one). Nothing can stand in for them, as the general march does for its kernels: until one is ready, the smoke it draws isn't drawn. In 0.2.0 each was compiled once a smoke came into view. The first time a game ran, on an Apple M4, that held the frame up by 0.1 s for volumetric smoke and 0.4 s for faceted smoke at the best step, as Bevy compiles on the spot on macOS. With Bevy's background compiling, which Windows and Linux use, the smoke in view was missing for as long instead (5 frames and 15, timed on the same M4). Crystal puffs are ordinary meshes, so theirs still wait for the first puff in view. The fires' march and what evens its grain out, and the shockwaves' march and bend, are compiled then too, for the camera's own MSAA setting alone: 0.4 s of a game's very first launch on the M4, and 0.01 s of later ones. For both settings it would be twice that, and an orthographic camera, which draws no blasts, makes none.

## The faceted style

It reuses the flood fill, timeline, holes and rule, and replaces the density with geometry:

- **Puffs:** the core seeds one puff per ~0.9 m cell of filled voxels, deterministically from the smoke's seed, so every machine has the same puffs. Each is an icosahedron, dodecahedron, octahedron or cube that tumbles slowly, pops in when the growth front reaches it and shrinks away as the smoke dissolves.
- **Surface:** the puffs' signed distance fields merged with a polynomial smooth minimum (`blend`), so neighbouring puffs fuse into one lumpy cloud while each keeps flat facets.
- **Walls:** the surface is clipped to the fill (plus a small `overhang`), so it never pokes through a wall or around a door jamb further than the volumetric smoke would.
- **Holes:** bullets cut hexagonal tunnels and HE grenades an icosahedral cavity, with the same timings as the volumetric style.
- **Rule:** the core evaluates the same field on the CPU (`FacetRule::Exact`); or, never blocking a line the picture leaves clear, each puff's hard polyhedron clipped to the ball of `Puff::room` (`FacetRule::Chords`), or only its inscribed sphere (`FacetRule::Core`). `occlusion` under the exact rule sphere-traces the field. `blocks_sight` first bounds the amount with exact chords: the blended surface lies at or below the plain minimum of the puffs, so it contains every puff's hard polyhedron (clipped to the ball of `Puff::room`, inside the fill's space, and minus a capsule around each hole); and a chain of smooth minima lies at most the blend radius below that minimum, so the surface lies inside the polyhedra grown by the blend radius. A line whose lower bound reaches the threshold is blocked, one whose upper bound can't is clear, and only the rest (lines within 2 cm of the threshold) are traced. The trace places each surface crossing to about `MIN_STEP` (5 mm), so the 2 cm keep the two answers apart unless a line crosses the surface many times; a test checks them against each other on random lines through clouds with holes (`blocks_sight_matches_occlusion`; 730,000 lines with `--ignored`). Grown clouds then cost about what the core rule costs, half a volumetric check. The chord rule is that lower bound on its own: each puff's chord is worked out once per line, the first time a bin cell lists the puff, and what it adds to the length counted so far, outside the holes, counts at once. No addition is below 0, so `blocks_sight`, which stops early, gives exactly the answer `occlusion` implies. It costs about what the core rule costs and counts more, though not much more: in the demo's views, 66–70 % of the exact rule's amount in a grown cloud against the core rule's 59–64 %. Most of the rest is the blend between puffs, which only the exact rule counts.

Rendering is sphere tracing against that field:

- only the screen rectangle covered by what the puffs occupy at this tick is dispatched: each puff's bounding sphere plus the blend radius (`CloudState::active`), padded by how far blended puffs can reach past that ((corner ratio − 1) × blend), so the picture never draws less than the rule counts;
- a uniform grid of bins lists the puffs that can reach each cell;
- far from the surface a step only tests bounding spheres, and polyhedra, the wall clip and holes are evaluated only near it;
- normals are analytic, so facets are exactly flat;
- shadows are traced through the puffs (or read from the baked volume at lower dial steps);
- a ray that runs out of steps is drawn as smoke ("fails closed").

At reduced resolution the work is split so that only pixels that need it are traced at full resolution:

1. **Coarse pass:** one ray per 2×2 or 4×4 block. It records the hit distance, the normal, the expensive part of the lighting (shadow ray, occlusion) and how near it came to any surface.
2. **Classify:** each pixel looks at its four surrounding coarse samples. If they prove the pixel is inside one facet, or on a convex edge between two (the surface is then the farthest of their planes), it is shaded right there, with a per-pixel normal and the samples' lighting. Empty pixels are cleared. Everything else goes into a queue.
3. **Retrace:** the queue (silhouettes, creases between puffs, shadow edges) is traced and shaded at full resolution, one invocation per pixel via an indirect dispatch. It starts just in front of the surface and reuses the coarse lighting where the samples on the same facet agree. Keeping the expensive pixels together stops them holding up cheap ones in the same SIMD group.
4. **Composite:** the result is blended over the scene.

Reduced resolution only pays while puffs are big on screen, so the divisor steps down by itself once the nearest smoke's puffs span fewer than about 30 pixels per step. At 1080p with a 45° field of view, the 2×2 steps trace at full resolution beyond ~15 m, and the 4×4 steps drop to 2×2 beyond ~8 m.

Why faceted costs more than volumetric, though its edges are hard: the puffs melt into each other, so the surface only exists as a formula that blends about ten nearby puffs, each turned to its current angle and tested against up to twenty faces; the shape changes every tick, so it can't be baked; and a hard edge has to be found exactly (a soft one forgives a coarse sample). The crystal style drops the melting, and with it most of the cost.

## The crystal style

- **Puffs:** the same seeding as faceted, without the blend, each sized to fit inside the fill's space at its largest.
- **Drawing:** one entity per puff with a flat-shaded mesh built from the same face planes the core checks against (`polyhedron_mesh`), drawn double-sided by Bevy's PBR renderer. Each frame, before Bevy works out what is visible, the puffs are moved, scaled, shown and hidden to match the core's snapshot at the drawn tick, so each is drawn in the frame the rule counts it. They are lit by every Bevy light, cast and receive shadows, and write depth, so volumetric smoke and everything else sorts against them correctly.
- **Holes:** a puff shrinks until its corners clear each open hole's core, so a shot knocks crystals out of the way along its path and they grow back as the hole closes. Picture and rule use the same puff sizes.
- **Rule:** the exact length of the segment inside the union of the polyhedra (`smokescreen::chords`): a bounding-sphere test, then a slab test per pair of faces. As with the faceted chord rule, each puff's chord is worked out once per line, the first time a bin cell lists the puff, and what it adds to the length counted so far counts at once, so `blocks_sight` stops as soon as the line is blocked. Working out each chord again in every cell that listed its puff took three times as many chords and, at 0.8 m through grown clouds, twice the time. With `sight_threshold = 0` (blocked on any contact), what players see is exactly what blocks.

## Fire and shockwaves

A `Fireball` (`src/fire.rs`) and a `Shockwave` (`src/shockwave.rs`) are looks, so none of this is in the core or in any rule. They share how they find their way (`src/spread.rs`), and from then on each is drawn from its age alone.

- **The way out.** A flood fill runs once per blast, on a worker thread but for browsers, which give Bevy none, in a grid of its own whatever the blast's size: 48 × 28 × 48 voxels for a fire (0.6 m each for a bomb, 0.16 m for a grenade), 64 × 36 × 64 for a wave, which has further to find a door. Each voxel keeps how far it is by the way there.
- **Why not the core's fill.** That one steps from voxel to voxel, which is all smoke needs, but calls a ball with flat sides equally far, and has no idea which way anything is flying. This one also keeps, per voxel, the last corner the way there turned (as Theta* does), and measures straight from that. So a wave is round, comes out of a doorway as if it had gone off there, and what a blast throws through one fans out from the frame. Voxels wait in buckets by distance, and each is handed on about once. On an Apple M4 a fire takes 1–2 ms and a shockwave 3–8 ms, about three times that on a slow, shared cloud core. In Chrome on the same M4 it's 4–6 ms and 12–20 ms, in one go on the main thread, which can cost a frame: `Fuse::Waiting` gets it over with before the blast.
- **Corners.** Going any way but away from the blast costs a fire extra distance, the more the harder it's thrown, so it jets out of a door and only licks round the frame. That's charged after the ways are found: a flood that minded would cut every corner round, and there would be none to fly on from.
- **Walls.** The level is asked about each of its own voxels between two neighbours, so a wall thinner than a blast's voxel still stops it, and a door about as wide as one lets it through. It starts on its own side of what it lies on or against: where it goes off, or if a floor or a wall reaches into the level's voxel there, from the open one near it with the least wall on the way. (From the nearest of its own voxels, which are bigger, most bombs lying on a floor up to 30 cm thick went off in the room below.) Of two with as little wall and as near, it takes one in open air: from the far end of the voxel a mesh reaches into, the hollow inside the mesh is no further. A level made of voxels can't say which side is which of something much thinner than they are: of blasts right under a ceiling 10 cm thick, in voxels of 30 cm, a third come out above it. Solid voxels beside the way carry it on, so the GPU's filtering reads right up to a wall; one with both sides reached takes the later side's, or the earlier would shine through.
- **Under the ground.** Only the surface of a terrain or a mesh is solid to the level, so the voxels right under it are open. A blast in there stayed there: at most a strip of flames showed along the ground. So if the spot it would start from is inside, and the voxel above where it goes off is solid, it starts from the nearest spot in open air two voxels up instead, right above the surface. Of 100 grenades 10–20 cm under a flat terrain 46 didn't show, now all do; of those 20–30 cm under it, 82. The level can't tell a thin roof from the ground, as the air of a cellar under a terrain counts as inside just as the soil does: right under a roof of 10 cm with the terrain right on it, where half of the blasts 10–20 cm below the ceiling came out on top, all do now. With 30 cm of roof and soil nothing changes, as long as the nearest open spot is straight below the blast. That's what tells a ceiling from a wall that goes on down into the ground.
- **Upload.** One 16-bit float texture a blast: four numbers a voxel for a fire, with its corner (516 KB), one for a wave (295 KB).

**Fire** (`fire_march.wesl`):

- **From its age alone.** A point is inside when the fire has had time to reach it. The tiling noise pushes the surface in and out in lumps, and is stretched with the front, so the lumps go out as the fire does.
- **Thrown or burning.** `Fireball::force` turns the noise's place from where a point is into which way it is from the last corner. At 1 the lumps are streaks, drawn out from the middle and breaking up as they slow; the blast empties its middle; and all of it thins and sinks. At 0 they're round, and roll upwards. Close to a corner, where all directions meet, it eases back to round, or the noise would be finer than the steps.
- **March.** Per camera and fire, at half resolution or less, from where the ray meets the front: clear air is skipped by the distance to it. Burning, a ray ends within a few steps of the surface. Smoke is the dear part, as rays go a long way through it, so its steps are longer. After a skip a ray lands back on its own jittered grid of steps: straight from the skip, neighbouring rays would line up and show as grain. The jitter moves on the fire's age, not a frame count, so everyone drawing the same tick sees the same grain.
- **Skipping.** No way out is shorter than the straight line from where the fire was lit, so a ray outside the front skips as far as that allows. Further in, where walls make the way round longer, it skips a voxel at a time. Going by the way alone, as it first did, a ray that came through a wall skipped right over the fire behind it: the way to the wall's near side is long, however near the fire is. One sees that where a game hides a roof to show the room under it. From above, fires in such a room hid 85 % of what they should, and 95 % now.
- **Grain and resolution.** A fire's skin is crisp and its steps are long (0.24 m for a bomb, to the smoke's 0.07), so the jitter shows as grain. Up close the smoke marches at a quarter of the resolution, and there a fire's grain would be dots four pixels wide. So each of the march's pixels takes the average of the 3×3 rays round it (`fire_smooth.wesl`). Interleaved gradient noise spreads the shares of a step that any nine neighbours start at about evenly, so together they see about what far shorter steps would. That blurs what's finer than a few of those pixels, so how coarsely a fire may be marched goes by how deep its skin is on the screen: at least 7 of the march's pixels for burning fuel, and 4 for a blast, whose lumps are bigger for their skin. At 1080p that's a quarter of the resolution, whatever the dial says, for a bomb 10 m away from its first instants on, and for one 30 m away once it's 0.3 s old. Where not even the dial's own resolution allows it, the fire keeps that, and its grain.
- **How true that is.** The reference is a march at half the resolution with steps an eighth as long, which skips nothing. Fifteen moments of a bomb, burning fuel and a grenade, seen from 5, 10, 19 and 32 m away at the best step, are off from it by 6.0 levels of 255 (root mean square), and were by 7.0 at half the resolution with their grain. Flicker from frame to frame fell by two-thirds for a bomb 0.4 s old, 10 m away. On an Apple M4 a bomb's fire takes 1.0 instead of 1.9 ms from there, and burning fuel's 1.0 instead of 2.1. The smoothing costs nothing measurable, as smooth texels spare the composite its depth reads.
- **At edges.** The average mustn't smear a fire over a post that stands in it. A ray the scene stops short of the fire's far side depends on how far off the scene is, so the march marks it, by adding 2 to how much of the scene shows. Where one of the nine is marked and they don't agree anyway, they count by how close the scene is to where it is at the pixel, as in the composite. Everywhere else the depth stays unread.
- **Composite.** The smoke's own, after the smokes, the farthest fire first. Each fire in view is marched into a texture of its own, so one pass marches them all and one lays them all over the scene: on a tile-based GPU every pass over the picture loads and stores all of it, and Bevy's diagnostics count only one pass of a name a frame.
- **Behind a smoke.** The smokes are on the picture by then, so a ray that found fire goes back over the way there: through each smoke's baked density, up to 24 steps and until it's as thick as the smoke's own march draws opaque, and that much less of the fire shows. So a smoke hides a fire behind it pixel by pixel, one that reaches round its edge shows there, and a blast that cleared itself a hole shows through that. It costs nothing measurable. Looking before the march too, to spare the rays a smoke hides wholly, saved nothing.
- **By the smoke as it's drawn.** The noise leaves nothing of the thin smoke at an edge or round a hole. Going by the cloud the rule counts, a fire stopped well short of the smoke one sees, with a strip of sky between, and didn't show in a hole at all. So the density is cut with the smoke's own noise, a read a step where it isn't solid, with the average for the finest wisps. What shows is within 1–4 % of the fire of what the smoke lets through, holes and all, and within 6 % halfway through its fade, and errs towards less. `SmokeSettings::noise_within_rule` holds here too. Faceted smoke is solid or nothing, and its faces aren't in the baked density: they're taken to be where that's a third of full, and nearer the edge while puffs come and go. Up to 5 % of a fire shows on solid faces that way, and 2–15 % of it is missing beside them, or 40 % in a bullet's tunnel.
- **Light.** None of its own on the level: the game gives the blast a `PointLight`.

**Shockwaves** (`shock_march.wesl`, `shock_bend.wesl`):

- **The shell** stands where the way out is as long as the wave has got by now: fast at first and slowing as a real one does (its age to the power 0.6). The air in it is squeezed at the crest and a little thin behind.
- **March**, at a quarter of the resolution: a ray jumps to the shell and steps through it, adding up how it turns towards the denser air. That's nothing to speak of straight through, and most where it grazes the shell, so a wave shows as a ring without being drawn as one. Each step takes the change in squeeze between its ends, so a whole crossing adds up right wherever the steps fall.
- **Near and far.** A ray crosses the shell twice, so there are two textures, each with how far off that side is. The bend, at full resolution, then settles for each pixel which side is in front of what's drawn there. Deciding that at a quarter of the resolution left teeth along every wall.
- **Bend.** The picture is read and written back whole, once, after everything in the world and TAA, and before bloom and tone mapping. What's in front of the wave, such as a gun in hand, isn't bent, nor smeared over what's behind it.

**The smoke a blast clears** isn't theirs but the core's: an explosion's hole, which picture and rule have alike. `SmokeExplosion::grenade` (a radius of 4.5 m) and `bomb` (14 m) are sized to go with the waves, and crisp (`Smokes::crisp_explosion`).

- **A crisp edge.** Faceted and crystal smoke is cut at four fifths of an explosion's radius. A plain one thins volumetric smoke over the outer 55 % of it: 2.5 m of thin smoke round a grenade's clearing and 7.7 m round a bomb's, most of which the noise takes while the rule still counts it. A crisp one cuts volumetric smoke where it does the others, over a metre at most: three voxels, so none of them show. It doesn't thicken as it closes either. The smoke rolls back in from the edge, as thick as it was.
- **Behind the wave.** The edge gets out as its age to the power two thirds, to the waves' 0.6, and takes a little longer than they do: 0.06 s for a grenade's 3.6 m and 0.13 s for a bomb's 11.2 m. From the first tick until it's open it's 0.2 m behind a grenade's wave, and at most 0.6 m behind a bomb's (`a_blasts_clearing_opens_behind_its_wave`). A plain explosion takes 0.12 s, whatever its size. At these sizes one fell 2.4 m behind a grenade's wave, and at the 3.5 m of `HoleSettings` 3.1 m: the wave ran through smoke that then stayed where it was.
- **Walls.** By default an explosion clears whatever smoke is within its radius. With `HoleSettings::explosion_through_walls` off, the core leaves out the clouds it has no straight line to, for picture and rule alike (`smokescreen/src/reach.rs`). It tries a line to one voxel in every 2³ of the cloud, middle to middle, until one meets no solid voxel. It asks the level about its voxels just as a fill does, so a `VoxelObstacles` answers as what it was made from would, and a late joiner finds what everyone found. An explosion in a solid voxel, one that a floor reaches into or the barrel that blew up, starts from the nearest open one up to three voxels away. Each cloud near an explosion is asked about once. In the test level that took 10 to 30 queries where a line reached the cloud, and up to about 8,000 behind a wall: 0.01 to 0.06 ms on the M4 with a `VoxelObstacles`, and beside a mesh up to 0.1 ms. It's one answer for the whole cloud, as a hole is a sphere to the rule and the bake: cutting one off at a wall would take a grid of its own for each.
- **Hollow walls.** A mesh is only its surfaces to the core, so the voxels between the faces of a wall are open, and no line gets out from in there. The nearest open voxel is often one of those. Of the explosions up to 30 cm off a mesh, 22 % reached no smoke at all, and beside a crate or a boulder half. From the middle of a mesh barrel 60 cm wide, none reached any. So if no line from the first start reaches the cloud, and that start is beside something solid and inside, there's a second one (`out_of_hollow`), on the explosion's own side: the first open voxel on the way from the nearest voxel middle in open air, through voxels that something only reaches into. Where there's no open air to the level, in a barrel or in a room under a terrain, it's the nearest open voxel that touches nothing solid. What the first start reaches is cleared as before.
- **Where that goes wrong.** Of 6,400 explosions beside meshes with a straight line to a smoke, past the real triangles, 1.2 % still clear nothing, and of 5,600 without one 1.7 % clear it all the same: right against walls thinner than half a voxel, in gaps narrower than a voxel by a wall of 20 cm (one in four), and at the front wall of a bunker whose passage is 80 cm wide (one in three). All get out of the middle of a mesh up to 90 cm wide, but none out of one 1.2 m wide and high, or bigger, such as a car.
- **What it opens.** Of 180 lines at eye height through a grown smoke, from all round and up to 2.5 m off its middle, half a second after the blast, before the presets and with them (`explosion_presets_open_the_smokes_in_reach` checks they open at least 95 and 85 %):

| Open | Volumetric | Faceted | Crystal |
|---|---|---|---|
| before the blast | 2 % | 7 % | 12 % |
| a grenade in the middle, 3.5 → 4.5 m, crisp | 6 → 98 % | 46 → 99 % | 86 → 100 % |
| a bomb 8 m off, 6 → 14 m, crisp | 2 → 90 % | 7 → 100 % | 12 → 98 % |
| a bomb 12 m off, 6 → 14 m, crisp | 2 → 13 % | 7 → 20 % | 12 → 24 % |

## The performance dial

Every camera has one number, `SmokeCamera::quality`, from 0 (cheapest) to 1 (best) in six steps, applied to whichever of the volumetric and faceted styles is on screen (crystal smoke is ordinary geometry and has no dial):

```rust
commands.spawn((Camera3d::default(), SmokeCamera { quality: 0.6, ..default() }));
// MINIMUM / LOWER / LOW / MEDIUM / HIGH / ULTRA are 0.0 / 0.2 / 0.4 / 0.6 / 0.8 / 1.0.
```

To hit a frame-time target instead, give it a budget:

```rust
app.add_plugins(bevy::render::diagnostic::RenderDiagnosticsPlugin); // GPU timings
commands.spawn((Camera3d::default(), SmokeCamera::budget(1.5)));      // ms of GPU time
```

The budget controller re-decides the step every frame:

- It predicts each step's cost from how much of the screen the smokes cover this frame, times a per-step factor, times a scale it learns from the measured GPU time of the smoke passes. It reacts the moment a smoke fills the screen, not two frames later when the slow frame is measured.
- It drops steps immediately and climbs back one step at a time, after the next step has fitted with room to spare for 30 frames, so it doesn't oscillate.
- `quality` becomes the ceiling: `SmokeCamera { quality: 0.8, budget_ms: Some(1.5), ..default() }` never goes above "high".
- The `SmokeQuality` component on the camera reports the step in use, the resolution volumetric smoke is marched at, the measured and predicted milliseconds and the coverage, for HUDs and logs.
- It counts smoke only: fires and shockwaves come on top of the budget.
- Without GPU timestamp support it warns once and holds a cautious step.

In the demo's scripted test (`SMOKE_DEMO_SCRIPT=budget`), the camera walks from 24 m into a smoke and back out. With the faceted style and a 250 ms budget on the software rasteriser, 11 of 750 frames were over. One of them was a one-off shader compile, which that rasteriser counts as GPU time. The other 10 were at most 17 % over, all while the camera was moving. With the volumetric style and a 40 ms budget, 6 of 734 frames were over, by at most 13 %.

To pin individual knobs instead, set `SmokeCamera::facets` or `SmokeCamera::volumetric` to a `FacetQuality` / `VolumetricQuality`.

**Coarser close up.** A step's volumetric resolution is the finest it marches at. Close up, the finest texel of the noise (2.6 cm with the default `SmokeSettings::noise_frequency`) spans several pixels, so marching every pixel there pays for the same picture. With `VolumetricQuality::resolution_by_distance` (on at every step), each camera marches as coarse as still gives every texel of the finest noise a raymarched pixel of its own at the far side of the farthest volumetric smoke on screen: ⅔, ½ or ¼ resolution. The quality controller picks it with the step (`quality::march_resolution`), once per camera and frame. It goes coarser only once that smoke is within 0.8 of a resolution's distance limit, and back finer only past the limit, so a camera walking to and fro at a limit doesn't flip between two grains. In the demo's budget walk at the best step, the march went to ⅔ 12.9 m from the smoke's middle and to ½ at 8.2 m on the way in, and back to ⅔ at 12.0 m and to full resolution at 17.8 m on the way out: four changes in the whole walk.

**Measured depth.** Taking the far side of the smoke's box is cautious: rays end inside a dense cloud long before it. So by default (`SmokeCamera::measured_depth`) the march measures how far its rays actually see smoke, and the controller picks the resolution from that:
- Each ray carries the end of the last step that held smoke while more than a fifth of the scene still showed through it. Carrying it cost nothing measurable on an Apple M4.
- On frames the camera measures, the march writes it to a texture at its own resolution. A small pass (`smoke_depth.wesl`) counts each 8×8 tile's farthest into a histogram of 0.25 m bins, and the histogram is read back.
- The controller takes the 97th percentile, from the frame three frames back, if the camera hasn't jumped (moved over a metre in a frame) since. It goes to a resolution once the depth is within its limit, and back finer once the depth passes 1.25 times the limit. Between measurements it keeps the last one, and after a jump it falls back on the far side of the boxes until a new one comes.
- It measures on every fourth frame, and only where that could make the march coarser than the boxes allow: where the nearest point of a smoke's box on screen is within a coarser resolution's limit (none of a ray's smoke is nearer). Elsewhere, such as far away or at the steps that already march at a quarter, it costs nothing. A measuring frame costs about 0.05 ms more on an Apple M4 at 1080p; every frame, that cost 0.06 ms in the demo's far view, where the nearest corner of a grown cloud's box is just within reach of two-thirds but its rays see smoke no nearer than 29 m.

In the demo's close view the 97th percentile is 7.0–8.25 m, against 12.1 m to the far side of the box, so every step close up marches at a quarter. On an Apple M4 at 1920×1080 that took the best step from 1.46 to 0.98 ms with one smoke, and from 2.69 to 1.27 ms with two overlapping smokes. With the composite's shortcut as well (section 5), which those times leave out, it's 0.75 and 1.08 ms. At mid-range (15 m against 18.9 m) the best two steps go from ⅔ to ½. `tools/fairness.py --volumetric` passes at every step, and with `noise_within_rule` capped or filled nothing the rule blocks shows through.

The readback comes a frame or two after the march. Read three frames late, it lands on the same frame every run in the demo's captures, which wait for the GPU every frame. In a game it varies with the GPU's latency, so two players at one tick may march at different resolutions for a few frames. That stays inside what the dial already allows: a quarter is what the two cheapest steps always march at.

### What each step does

![The dial](dial.jpg)

*The pictures, and the costs relative to ultra written on them, are from the software rasteriser this was first built on, at 960×540. The table has an Apple M4's.*

| Step (`quality`) | Faceted | Cost¹ | Volumetric | Cost² |
|---|---|---|---|---|
| ultra (1.0) | full resolution, traced shadows and occlusion | 29.6 ms | full resolution (coarser close up), 128 steps of 0.07 m | 0.32 ms |
| high (0.8) | coarse 2×2, traced shadows and occlusion | 14.6 ms (0.49) | ⅔ resolution, 96 steps | 0.27 ms (0.85) |
| medium (0.6) | coarse 2×2, baked shadows, traced occlusion | 10.6 ms (0.36) | ½ resolution, 72 steps | 0.26 ms (0.82) |
| low (0.4) | coarse 2×2, baked lighting | 9.8 ms (0.33) | ½ resolution, 48 steps | 0.23 ms (0.73) |
| lower (0.2) | coarse 4×4, baked lighting | 7.7 ms (0.26) | ¼ resolution, 40 steps | 0.16 ms (0.49) |
| minimum (0.0) | coarse 4×4, baked lighting, looser hit tolerance | 7.5 ms (0.25) | ¼ resolution, 28 steps | 0.16 ms (0.51) |

¹ With the smoke covering two-thirds of the screen; in brackets, relative to ultra. At mid-range the reduced resolutions don't apply (see above) and the steps cost 6.6 / 4.7 / 3.5 / 3.3 / 3.2 / 3.1 ms (1.0 / 0.71 / 0.53 / 0.50 / 0.48 / 0.47).
² With the smoke at mid-range, where the two cheapest steps cost the same. Close up, covering two-thirds of the screen, where every step marches at a quarter (see Measured depth above), the steps cost 0.75 / 0.71 / 0.69 / 0.65 / 0.62 / 0.66 ms (1.0 / 0.95 / 0.93 / 0.87 / 0.83 / 0.87).

What the smoke adds to a 1920×1080 frame with MSAA on an Apple M4, from the demo's tier sweep (`SMOKE_DEMO_SCRIPT=tiers`), the median of five runs (ten, in two batches, for volumetric smoke). That's without exact edges, which add about 0.3 ms at every step (section 5). Metal's GPU timestamp queries lose the device, so there the sweep times whole frames instead, each waiting for the GPU, and subtracts the same view without smoke; that counts the CPU's share of drawing the smoke too. On the software rasteriser, the faceted steps cost 1.00 / 0.52 / 0.42 / 0.36 / 0.29 / 0.27 of ultra close up, and the volumetric ones 1.00 / 0.51 / 0.44 / 0.29 / 0.19 / 0.16 at mid-range. Run the same sweep on your target hardware. The budget controller only uses ratios like these to guess what a step change will save; it learns the absolute cost from your GPU.

## Fairness

Two kinds are kept apart here. Between players, everyone must see the same smoke, whatever their step of the dial: this is what competitive play needs. Against the rule, the picture should agree with `blocks_sight`, which matters when the rule decides what a server sends, what bots see or what abilities reach (see "The picture against the rule" below).

A step may change how precisely smoke is drawn, never its shape. The shape decides who can see whom, so a player on the cheapest step must not see through smoke that a player on the best step can't. Where a step cuts corners, it errs towards more smoke:

- **Silhouettes:** every faceted pixel that could be on or near a silhouette is traced again at full resolution. A coarse ray notices any surface a full-resolution pixel could show, so pixels are only skipped or interpolated when that is provably safe.
- **Hit tolerance:** a looser tolerance (cheaper steps) can only thicken a silhouette, by at most that many pixels.
- **Step budgets:** a faceted ray that runs out of steps is drawn as smoke.
- **Volumetric:** the steps change resolution and step length, never the density. Gameplay queries run in `smokescreen` and don't depend on the dial.

`tools/fairness.py` checks this on the tier sweep's silhouette masks (`SmokeSettings::debug_silhouette` draws faceted and crystal smoke flat magenta). Across three distances and all six steps, no pixel that is smoke at "ultra" is missing at any cheaper step, beyond the one-pixel anti-aliasing band. The cheapest step adds a fringe at most one pixel wide (1,886 extra pixels on a 960×540 frame filled with smoke):

![Fairness check](fairness.jpg)

On an Apple M4 at 1920×1080 the sweep finds the same: nothing missing beyond the band at any step or distance, and close up the cheapest step adds 4,370 pixels around 1.3 million of smoke. At 960×540 the M4 misses that by one pixel: far away at "low", a row along the smoke's lower edge ends three partly covered pixels early.

Volumetric smoke has no hard silhouette, so for it the demo's `agreement` run at each step (`SMOKE_DEMO_TIER`) records how much of the scene shows through every pixel, and `tools/fairness.py --volumetric` compares each step's with the best step's, away from the smoke's outline. The noise, sampled at fewer and longer steps, falls a little differently: most at the two cheapest steps, which march at a quarter of the resolution, and on small, far smokes, where a few pixels are a large share. The tool fails if more than 1 % of a view's smoke pixels let more than 0.3 more of the scene through at any step, enough to make out something the best step hides. In the demo's four views at 960×540, grown, 0.8 s into the bloom and halfway through the fade, at most 0.65 % do: 11 of the far smoke's 1,694 pixels halfway through the fade, at the cheapest step (0.51 % with `NoiseWithinRule::Filled`, 0.18 % with `Capped`). Close up, at most 15 of 287,639 do. A blast's clearing (`SMOKE_DEMO_SWEEP_BLAST`) leaves so little of the far smoke that a few pixels pass the bound for a moment. Of 99 moments in the lives of a grenade's and a bomb's, the cheapest step does at 3, all of them the grenade's: at most 1.35 %, 10 of 740 pixels, 1.6 s after it. The average is 0.3 %, and in the other views it's never more than 0.42 %. Explosions without a crisp edge do no better (3 of 85 moments, at most 1.13 %). Smaller differences are more common. The share of the smoke's pixels that let more than a tenth more of the scene through, at the worst step and age:

| View (smoke pixels) | Minimum and lower | Low, medium and high |
|---|---|---|
| far (1,700–8,500) | 8.6 % | 0.87 % |
| front (8,800–42,000) | 2.5 % | 0.16 % |
| close (55,000–299,000) | 0.64 % | 0.02 % |
| edge (8,400–68,000) | 1.1 % | 0.04 % |

With `Capped` those reach 2.3 % and 0.21 % (the far view 0.8 s into the bloom, the front view grown), with `Filled` 6.3 % and 1.7 % (the far view halfway through the fade). Between machines the picture is the same, as nothing drawn follows a machine's own clock: the demo's `SMOKE_DEMO_CLIENT_CLOCK`, which starts its app's clock ahead of the ticks, changes no pixel. While the noise still moved on each app's clock, two clients 20 minutes apart differed by more than a tenth on 11 % of a grown cloud's pixels close up at the best step, and by more than 0.3 on 4 %.

Smoke that grows with the wind does as well while it's grown: 8.3 and 12.6 seconds after the pop, in two winds, at most 0.18 % of a view's smoke pixels let more than 0.3 more of the scene through than at the best step. Halfway through the fade the far smoke is down to some hundred pixels. In one of three winds 3.1 % of them pass the bound there, 19 of 610, and in the other two at most 0.9 %. A second earlier it's at most 0.3 % in all three.

### The picture against the rule

`tools/agreement.py` compares the picture with the core, pixel by pixel, from four places (`SMOKE_DEMO_SCRIPT=agreement`, with `SMOKE_DEMO_STYLE=faceted` or `crystal`): for the segment from the eye to the scene behind each pixel, it asks the core for `occlusion` and `blocks_sight` at the default 0.8 m. Results on 960×540 frames on an Apple M4, in the demo's current level (the low wall now stands in front of the smoke), not counting the one-pixel band along silhouettes and depth edges:

| View | Style | Smoke drawn (pixels) | Touched by cloud, drawn clear | Drawn, touches no cloud | Blocked by the 0.8 m rule, drawn clear | Drawn, 0.8 m rule says visible |
|---|---|---|---|---|---|---|
| far | faceted | 11,687 | 0 | 0 | 0 | 129 |
| front | faceted | 51,274 | 0 | 0 | 0 | 3,389 |
| close | faceted | 336,613 | 0 | 0 | 0 | 55,395 |
| edge | faceted | 85,361 | 0 | 0 | 0 | 9,666 |
| far | crystal | 10,168 | 0 | 0 | 0 | 97 |
| front | crystal | 42,451 | 0 | 0 | 0 | 2,036 |
| close | crystal | 262,399 | 0 | 0 | 0 | 34,921 |
| edge | crystal | 73,970 | 0 | 0 | 0 | 11,003 |

The software rasteriser gave the same zeros in the old level.

Both pictures match the core's surface exactly (the two "touch" columns): with `sight_threshold = 0`, what players see is what blocks. With the 0.8 m threshold the picture never shows through anything the rule blocks, but it draws thin edges and corners (less than 0.8 m of cloud) as solid smoke that the rule, and so a server or a bot, sees through. See `ROADMAP.md`.

Volumetric smoke is soft, so for it the demo draws how much of the scene shows through each pixel (`SmokeSettings::debug_transmittance`, with tonemapping off), and the tool compares that with the rule along the same segments. Without the noise (`SMOKE_DEMO_NOISE=0`) the picture is the coarse density the rule integrates. It is opaque wherever the rule blocks, and the amount of cloud it implies, −ln(transmittance) / extinction, agrees with the rule's to within 1 % halfway through the fade for segments through more than 0.05 m of cloud, and to within about 10 % on a grown cloud. The rest is the march's skip through empty space: where the filtered density is under 0.002 it moves on at least a voxel, which can step over the start of a cloud's edge. With the skip turned off the two agree to within 0.5 %. (Past −ln(0.05) / extinction, 0.43 m by default, the march draws the smoke opaque, so the picture says no more; with `noise_within_rule`, past −ln(0.01) / extinction, 0.66 m. Lines through more than that but less than the rule's 0.8 m are drawn opaque while the rule sees through them: with the noise on, at most 0.4 % of the smoke's pixels in a view (close up, grown), and none halfway through the fade.)

Smoke that grows with the wind is drawn as it counts too. Without the noise, in four winds and at four ages, none of the 6.1 million pixels where the rule blocked showed anything. With it, 4 to 10 % of a grown one's let more than 1 % of the scene through, by wind and age, where it's 8 to 9 % for one that stays. Halfway through the fade it's more, 40 to 81 % of the little it still blocks, against 37 %.

The noise only ever thins the smoke, so by default the picture shows through some of what the rule blocks: the fewest pixels of a grown cloud, the most once the fade adds to the erosion. Players all see the same thinning, so between them that is fair; a server or bots that use the rule see less than players there. `SmokeSettings::noise_within_rule` stops it in one of two ways. The rule blocks from 0.8 m of cloud, and each uses the gap between that and where its picture turns opaque:

- **`Capped`:** its march goes on until less than 1 % of the scene shows through, so its picture is opaque from 0.66 m of cloud, and the noise may take at most the 0.14 m left over from any ray, shared front to back by every smoke the ray crosses; past that the ray draws its smoke as the rule counts it, and stops sampling the noise, which makes it cheaper. No march that goes front to back can keep more noise with that promise: the noise never adds smoke, so once more than 0.14 m is gone, a line that turns out to hold 0.8 m can't be drawn opaque any more. Where a line holds more cloud than that, the billows are shallower, and a fading cloud stays a pale, smooth dome where the rule still blocks. Ending its rays at 5 %, as the default does, would leave the noise 0.37 m; the noise was then read for longer, and it cost 15 % more close up.
- **`Filled`:** its march ends rays at 5 %, as the default's does, so its picture is opaque from 0.43 m of cloud. The noise runs freely, and the march also adds up the cloud the rule counts along the ray, with the light it would scatter. At the end, from 0.43 m of that cloud to 0.8 m, the opacity the noise took is filled back in behind what was drawn, in that light. The billows stay; a fading cloud stays a textured dome where the rule still blocks. Close up at the best step on an Apple M4, `Filled` costs about what the default costs on a grown cloud and 6 % more halfway through the fade; `Capped` costs 13 % less on a grown cloud, and about the same halfway through the fade. Its fill used to start at 0.66 m, with the march going on to 1 %: that cost 7 % more, and at the two cheapest steps, which march at a quarter of the resolution, a few pixels just inside the edge of the blocked area let a little through (up to 16 by more than 1 %), as the blur met its steeper ramp.

Either way the stretches the empty-space skip steps over count as cloud the noise took, as a ramp from nothing up to the smoke the skip lands in, and thin smoke (wisps, edges, silhouettes) keeps all its noise. Each is compiled in only when chosen. Pixels the rule blocks that let more than 1 % or 30 % of the scene through, away from edges, at the best step (`Capped` and `Filled` alike):

| View | Blocked, grown | More than 1 % / 30 % show through | `Capped` or `Filled` | Blocked, 16.5 s | More than 1 % / 30 % | `Capped` or `Filled` |
|---|---|---|---|---|---|---|
| far | 9,994 | 10 / 5 | 0 / 0 | 3,080 | 572 / 551 | 0 / 0 |
| front | 43,444 | 1,670 / 1,055 | 0 / 0 | 13,073 | 3,838 / 3,342 | 0 / 0 |
| close | 277,262 | 27,004 / 15,445 | 0 / 0 | 71,272 | 27,449 / 22,687 | 0 / 0 |
| edge | 69,741 | 4,862 / 1,831 | 0 / 0 | 11,973 | 5,232 / 3,837 | 0 / 0 |

A blast leaves thin smoke at the edge of its clearing. The noise takes nearly all of that, so the clearing looks emptier than the rule has it, as a cloud does when it fades: the wider the edge, the more so. The same count for the presets' blasts, which have a crisp one, the grenade in the middle of the smoke and the bomb 8 m beside it (`SMOKE_DEMO_SWEEP_BLAST`):

| View | Blocked, 0.3 s after a grenade | More than 1 % / 30 % show through | `Capped` or `Filled` | Blocked, 0.3 s after a bomb | More than 1 % / 30 % | `Capped` or `Filled` |
|---|---|---|---|---|---|---|
| far | 566 | 330 / 303 | 0 / 0 | 766 | 194 / 32 | 0 / 0 |
| front | 2,844 | 2,110 / 2,008 | 0 / 0 | 3,138 | 2,025 / 423 | 0 / 0 |
| close | 29,884 | 25,676 / 25,389 | 0 / 0 | 10,325 | 9,325 / 1,786 | 0 / 0 |
| edge | 3,357 | 2,126 / 2,126 | 0 / 0 | 0 | 0 / 0 | 0 / 0 |

In the front view that's 3 % of the smoke's pixels after the grenade and 1 % after the bomb, against 2 % in a grown cloud. 2.5 s after, as the clearings close, it's 5 and 1 %. Blasts as wide that aren't crisp have an edge of 2.5 and 7.7 m, and there it's 35 and 23 %, then 15 and 18 %. Without the noise, nothing the rule blocks shows through a clearing in any of the three looks.

A crisp edge is drawn a tenth of a voxel further in than the rule has it (`HoleShape::drawn_edge`). The bake cuts smoke voxel by voxel and the GPU fills in between, which rounds a narrow edge off: along lines the rule only just blocks, the picture was up to 13 % short of the rule's smoke. So `Capped` let up to 2 % of the scene through there and `Filled` up to 14 %, on 0.6 and 0.05 % of the close view's smoke. Drawn further in, the picture errs towards more smoke, and both are back at zero (`a_crisp_edge_drawn_by_voxels_hides_what_the_rule_blocks` checks it line by line).

With either, every other step of the dial gives the same zeros, grown, 0.8 s into the bloom and at 16.5 s; what is left lies in the one-pixel band along the edges of the blocked area, widest at the two cheapest steps, where the march runs at a quarter of the resolution. Off, the setting costs nothing: each mode has its own march pipelines. Marching what the skip steps over instead of charging it (going back whenever a jump lands in smoke) made the picture without the noise agree with the rule to within 0.5 %, but cost 12–17 % close up at the top two steps on an Apple M4 and changed nothing visible with the noise on, which erodes that thin smoke anyway.

## Cost and memory

Rough cost model per camera (volumetric, "high" step, 1080p):

- **Raymarch:** `pixels covered by the box the smoke occupies / 2.25 × samples a ray takes × ~2.5 fetches` (one fetch where there is no smoke, three or four where there is). Nearer, the march is coarser (see Coarser close up and Measured depth): `/ 4` at mid-range, and `/ 16` close up. Counted in the demo's views at 1920×1080, at the default step ("high"):
  - A grown smoke at mid-range, its box over 23 % of the screen: 120 k rays × 12 samples ≈ 3.5 M texture fetches.
  - Close up, its box over the whole screen: 130 k rays × 16 samples ≈ 6 M. Dense smoke ends a ray early.
  - Standing inside one is cheaper per ray: it goes opaque within ~0.5 m.
  - Thin, dissolving smoke takes more samples a ray at a distance (17 at mid-range, halfway through the fade), capped by `max_steps`. Its box is smaller by then, so it takes fewer fetches in all (2.2 M).
- **Composite:** up to 9 fetches per pixel inside the scissor rectangle, most discarded after 4.
- **Bake:** ~55 k voxels × ~18 samples per changing smoke, about a million fetches each, less the voxels around the box the smoke occupies (most of the grid while it blooms or fades), and nothing for smokes that aren't changing.
- **CPU:**
  - per tick, the core's fill budget (about 0.2 ms while a fill is running);
  - per grenade, about 1 ms of sun and sky visibility rays on a worker thread (3 ms for faceted, none for crystal);
  - per frame, a few microseconds of bookkeeping, the snapshot of the tick being drawn (microseconds for volumetric smokes, about 20 ns per faceted or crystal puff; the current tick's too when the drawn tick is behind it, for `SmokeVision`), and moving the crystal puff entities. A server (no renderer) does only the snapshot;
  - at startup, ~0.6 s of CPU time for the noise texture, spread over all cores on a background thread while the window and GPU device are created.

The faceted style costs more per covered pixel than the volumetric one (it is sphere tracing polyhedra rather than sampling a texture): roughly 3–5× at the same dial step on the software rasteriser, and 12–40× on an Apple M4, where volumetric smoke got much cheaper in 0.2 (5–8× before). Its cost also depends on distance: close up, big flat facets are mostly shaded from the coarse samples; at mid-range many small facets mean many silhouettes and creases. Crystal clouds are a few hundred small meshes each: a few thousand triangles, plus shadow-map draws.

On an Apple M4 at 1920×1080 the volumetric style costs 0.05–0.20 ms for a distant smoke and 0.62–0.75 ms for one covering two-thirds of the screen, depending on the dial step (see the table above and the README's Performance section); a desktop GPU should do better. A bomb's fire costs 0.55–1.0 ms and its shockwave 0.9 ms, while they last. **Measure it on your hardware.** Where the GPU supports timestamp queries (not Metal, so far), the demo HUD shows per-pass GPU timings from Bevy's `RenderDiagnosticsPlugin`:

- `smoke_bake`;
- volumetric: `smoke_march`, `smoke_composite`;
- faceted: `smoke_facet_trace` at full resolution, or `smoke_facet_coarse`, `smoke_facet_classify`, `smoke_facet_retrace` and `smoke_facet_composite`.

You can read the same diagnostics in your own game; `bevy_smokescreen::quality::{VOLUMETRIC_PASSES, FACET_PASSES, BLAST_PASSES}` list the names.

**Smoke that grows with the wind** is sent to the GPU and baked anew every tick, and there's more of it to draw. At the default step, at 1920×1080 on an Apple M4, one adds 1.2 ms to a frame where one that stays adds 0.7, and eight add 5.4 where eight add 2.0. Eight that nobody looks at still add 2.4 ms, which is what sending and baking them takes. Letting the GPU go over from one fill to the next by itself would do away with most of that (`ROADMAP.md`). In the core each takes 20 µs a tick on average for its next fill, 105 at most, and 18 µs to put the cloud together from its two fills.

**Memory:** about 24 MB for the atlases and noise with the default 32 slots, and about 42 MB once there's a wind for smoke to grow with (lower `Tuning::max_clouds` for less), plus about 10 MB of faceted puff buffers. Per camera, add:
- volumetric: one RGBA16F buffer at smoke resolution (7 MB at 1080p and ⅔ resolution);
- faceted, at reduced resolution: a full-resolution RGBA16F layer (16 MB at 1080p), the coarse samples (8 MB at 2×2), and a retrace queue of 4 bytes per pixel shared by all cameras (8 MB);
- each fire in view: one RGBA16F buffer at its march's resolution, and another of its size where the grain is evened out (at 1080p, 1 MB each at a quarter of the resolution, 4 MB at half);
- shockwaves in view: two at a quarter of the resolution (2 MB at 1080p), however many there are.

Set `temporal_jitter: true` when the camera uses TAA. The jitter then changes every frame and TAA averages it into a smoother result than a higher step count would give.

## References

- Valve's CS2 announcement of dynamic volumetric smokes (reproduced by Gematsu): https://gematsu.com/2023/03/counter-strike-2-announced-for-pc
- CS2 smoke entity schema (`m_VoxelFrameData`, `m_nRandomSeed`): https://s2v.app/SchemaExplorer/cs2/client/C_SmokeGrenadeProjectile
- Community reverse-engineering of CS2 smoke voxels: https://memorin.app/mechanics/smoke-voxels
- Garrett Gunnell (Acerola), CS2 smoke recreation in Unity: https://github.com/GarrettGunnell/CS2-Smoke-Grenades
- Activision, Rendering of Call of Duty: Infinite Warfare (froxel volumetrics + lit particles): https://www.activision.com/cdn/research/2017_DD_Rendering_of_COD_IW.pdf
- Hillaire, Physically Based and Unified Volumetric Rendering in Frostbite (2015): https://www.slideshare.net/DICEStudio/physically-based-and-unified-volumetric-rendering-in-frostbite
- Schneider & Vos, The Real-time Volumetric Cloudscapes of Horizon Zero Dawn (2015): https://www.advances.realtimerendering.com/s2015/The%20Real-time%20Volumetric%20Cloudscapes%20of%20Horizon%20-%20Zero%20Dawn%20-%20ARTR.pdf
- Wrenninge, Kulla & Lundqvist, Oz: The Great and Volumetric (2013): https://history.siggraph.org/learning/oz-the-great-and-volumetric-by-kulla-lundqvist-and-wrenninge/
- Jimenez, Next Generation Post Processing in Call of Duty: Advanced Warfare (interleaved gradient noise): https://www.iryoku.com/next-generation-post-processing-in-call-of-duty-advanced-warfare/
- Akenine-Möller, Fast 3D Triangle-Box Overlap Testing (2001), for `VoxelObstacles::from_triangles`.
- Bevy `FogVolume` docs: https://docs.rs/bevy/latest/bevy/light/struct.FogVolume.html
