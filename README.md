<p align="center">
  <img src="ui/assets/icon-256.png" width="128" height="128" alt="WangunGIS logo">
</p>

<h1 align="center">WangunGIS</h1>

<p align="center">
  Open-source desktop 3D modeler for buildings, LOD1 to LOD3.<br>
  <a href="https://github.com/fakmalpradana/wangungis/releases">Download</a> ·
  <a href="docs/user/">User guide (Indonesian)</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="ROADMAP.md">Roadmap</a>
</p>

WangunGIS is an open-source desktop 3D modeler for building models at LOD1 to LOD3. It follows a SketchUp-like workflow: draw faces, then Push/Pull them into solids. It runs on Windows, macOS and Linux from one Rust codebase (egui/eframe for the UI, wgpu for rendering). LAS and LAZ point clouds can be imported and used as a reference to model on top of.

**Status: beta (v0.4.0).** Expect rough edges, and keep backups of anything that matters.

## Features

**Drawing and editing tools**
- Line, Rectangle, Circle, Polygon, Arc
- Push/Pull (including several objects at once, snapping to existing heights, and a "new solid" mode), Offset, Move, Rotate, Scale, Mirror (flip or mirrored copy across a red, green or blue plane), Eraser, Follow Me
- Copy while moving or rotating, with typed copy counts (`x5`, `/5`)
- Guide lines from the tape tool and the protractor (angles in degrees or as a slope)

**Groups, components, tags, outliner, paint**
- Groups and components (copies of a component share geometry), editable in place
- Tags with visibility toggles and colours, and a view that colours the model by tag
- Outliner panel listing every object, group and component
- Paint bucket with solid colors and PNG or JPEG textures (saved in the project and exported to `.glb`)

**Inference and snapping**
- Endpoint, midpoint, edge, face, guide, parallel and perpendicular snaps, with on-screen labels
- Axis lock with the arrow keys, angle input such as `30d`

**Units**
- Typed values with units (`5;4`, `250cm`, `1500mm`, `10ft`); display unit selectable (m, mm, ft) and remembered

**LOD2 roofs and solids**
- Roof tool: flat, shed, gable, hip and mansard roofs, with a typed ridge height and optional eave overhang (`2.5;0.5`)
- Fit a roof to a point cloud or a DSM GeoTIFF, with the error and coverage shown before you apply it
- Hip, gable and shed roofs on any upright prism outline (L, T, U, H, courtyards), using a straight skeleton
- Boolean tool: union, subtract and intersect two solids into one, in one undo step
- File > Check model: geometry check with val3dity error codes, re-checked after each edit while the window is open

**Windows and doors (LOD3)**
- Facade tool: rows of windows and a door on one wall or all walls, from a few sizes or a preset
- Component library: window frames, door leaves, balconies, canopies, sills, cornices and columns
- Window and Door tools: click a flat vertical wall to cut the opening, type `width;height;sill;depth` to size it
- Select an opening to move, copy (`3x` for a row) or delete it on its wall
- One building can hold LOD1, LOD2 and LOD3: the lower levels are made from the detailed one, and you choose which one is shown

**Point clouds**
- Import `.las` and `.laz` with a progress window, cached for fast re-import
- Snap to points while drawing, per-cloud point size, translate the cloud to align it
- Slice box (clip to an area) to isolate one building
- Section plane to look inside the model
- Show or hide each LAS class (ground, building, vegetation, ...) per cloud, and color points by file color, height or class

**Terrain**
- Import a single-band GeoTIFF DEM (File > Import DEM) as a terrain surface, thinned by a grid step to at most 500,000 triangles, in one undo step

**Building footprints**
- Import GeoJSON, Shapefile and DXF polygons as LOD1 blocks (File > Import building footprints), with height from an attribute or a fixed value, reprojected to the project CRS, in one undo step
- Or show them as a light layer (LOD0): outlines and fill only, for thousands of footprints at once
- Entity Info panel lists the attributes of the selected building

**Files**
- Native `.hew` format; export to `.obj`, `.stl`, `.glb`, `.3mf`, CityJSON 2.0 (`.city.json`, LOD1 to LOD3 with ground, wall, roof, window and door surfaces, all levels of a building, and components as `BuildingInstallation`), CityGML 2.0 (`.gml`) and 3D Tiles 1.1 (a folder with `tileset.json`)
- Autosave every 60 seconds with crash recovery, and prompts before discarding unsaved changes

**Languages**
- 16 UI languages. Indonesian and English are maintained; the other 14 are machine-translated drafts, marked with `*` in the language menu.

**Account**
- Official builds ask you to sign in with Google or GitHub (free). A sign-in stays valid offline for 7 days, and one account works on 2 devices; signing in on a third signs out the oldest. Help > Account lists your devices and lets you export or delete your account data.
- While signed out, modelling is locked, but Save and Export always work: your projects are never held back.
- Builds from source without the account settings (development builds, forks) run without a login. See [ADR-015](docs/adr/ADR-015-akun-lisensi.md) (Indonesian) and the privacy notice shown on the sign-in screen.

## Download and install

Pre-release builds (`-rc`) are for beta testing. Download the archive for your OS from the [GitHub Releases](https://github.com/fakmalpradana/wangungis/releases) page. Archives are named `wangungis-<commit>-<os>.tar.gz` (Linux, macOS) or `.zip` (Windows), each with a matching `.sha256` file. Builds are unsigned.

Installers (`.dmg`, Windows setup `.exe`, `.deb`) are also on the Releases page; see the [installation guide](docs/user/instalasi.md) (Indonesian).

The command-line tool `wangungis-automodel` (buildings in LOD 1 to 3 from a classified point cloud) is in the archives and the `.deb`, not in the `.dmg` or the Windows installer; see its [guide](docs/user/automodel.md) (Indonesian).

**Windows (x86_64).** Extract the zip and run `wangungis.exe`. If Windows shows "Windows protected your PC", choose **More info**, then **Run anyway**. If you get an error about `VCRUNTIME140.dll`, install the Microsoft Visual C++ Redistributable (x64).

**macOS (Apple Silicon only).** There is no Intel build yet. The binary is not notarized, so remove the quarantine flag (right-click → Open no longer works on macOS 15 and later):

```bash
tar -xzf wangungis-<commit>-macos-arm64.tar.gz
xattr -dr com.apple.quarantine wangungis-<commit>-macos-arm64/wangungis
./wangungis-<commit>-macos-arm64/wangungis
```

**Linux (x86_64).** Needs a Vulkan driver (for example `mesa-vulkan-drivers`). File dialogs need `xdg-desktop-portal` or `zenity`.

```bash
tar -xzf wangungis-<commit>-linux-x86_64.tar.gz
./wangungis-<commit>-linux-x86_64/wangungis
```

**Verify the download** (run in the folder holding the archive and its `.sha256`):

```bash
sha256sum -c wangungis-<commit>-linux-x86_64.tar.gz.sha256    # Linux
shasum -a 256 -c wangungis-<commit>-macos-arm64.tar.gz.sha256 # macOS
```

## Build from source

Install [Rust via rustup](https://rustup.rs). The right compiler version is installed automatically from `rust-toolchain.toml`.

```bash
cargo build --release -p wangungis --locked
./target/release/wangungis [file.hew]
```

## Known limitations

- Push/Pull preview is an outline, not a solid.
- File dialogs on Windows and Linux have not been tested by a human yet.
- Footprints: GeoJSON, Shapefile and DXF polygons only (no points or lines). In DXF only closed polylines and circles in model space count; blocks (`INSERT`), hatches and open lines are skipped, a polygon with a hole must be drawn as separate shapes, and the file carries no CRS, so you choose the EPSG. Blocks always start at z = 0: heights in the file are not read as elevation. A polygon whose rings touch itself, or that is too small, is skipped and counted in the status bar. The project CRS cannot be set after work exists, so a project with drawings but no CRS refuses the import; import into an empty project. Entity Info is read-only.
- DEM: single-band GeoTIFF only, at most 100 million pixels and 500,000 triangles after thinning. Heights are used as they are (no vertical datum change), buildings are not placed on the terrain, and the file is read on the UI thread. Like footprints, it needs a project without work or with a CRS.
- Point clouds: X and Y are reprojected to the project CRS on import (heights are not changed, and there is no datum grid such as RDNAPTRANS), and the slice box is axis-aligned. Moving a cloud is translation only. The cache in `~/.wangungis/cache/` is trimmed to 5 GB at startup, deleting the least recently opened caches first.
- 14 of the 16 UI languages are unreviewed machine drafts. Arabic is not laid out right-to-left.
- Roofs: the mansard roof works on rectangular boxes only, with fixed proportions. A solid that already has a roof, a stepped top or a sloped side is refused by the Roof tool. Boolean results must be one closed solid, and both solids must be outside groups and in the same tile.
- 3D Tiles: heights are ellipsoidal with no geoid correction, and there are no textures, feature attributes or levels of detail yet.
- Sign-in needs an internet connection; after 7 days offline the app locks modelling until you are online again.
- On a plane that also holds a drawing on the other side of a group boundary, new lines form a drawing of their own: they do not join older loose lines there and do not split the face of a solid, and a solid's own dividing edge cannot be erased.
- Paint is solid color only (no textures or transparency).
- User documentation is Indonesian only.

The full list is in [docs/user/uji-asap.md](docs/user/uji-asap.md) (Indonesian).

## Documentation

- [docs/user/](docs/user/): walkthrough, beta test guide and feedback format. These are written in **Indonesian**.
- [docs/adr/](docs/adr/): architecture decision records (language, UI, rendering, kernel, license, file format and more).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for setup and workflow, and [ROADMAP.md](ROADMAP.md) for the milestones and open areas. The full rules for contributors and AI agents are in [AGENTS.md](AGENTS.md) (Indonesian). In short: every behavior needs automated tests, geometry correctness comes before speed, and new dependencies need an ADR. The project is clean-room: no code, assets or branding from proprietary modelers.

## License

[AGPL-3.0-only](LICENSE). The bundled Noto fonts are licensed under the SIL Open Font License 1.1 (see `ui/fonts/OFL-*.txt`).

The name WangunGIS and its logo are not covered by the AGPL: see [TRADEMARK.md](TRADEMARK.md). Forks are welcome under their own name. Anyone who distributes a modified build, or runs it as a network service, must give its users the complete source (AGPL sections 6 and 13). Download official builds only from [GitHub Releases](https://github.com/fakmalpradana/wangungis/releases) and check the `.sha256`.
