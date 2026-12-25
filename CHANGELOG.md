# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project aims to follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- **View > Parallel** draws the model without perspective; drawing, snapping and box selection work the same, and switching keeps the size of what is in the middle.

### Changed

- The Top view now looks exactly straight down, with north up, and you can orbit all the way to vertical.

### Fixed

- Snapping now finds where two lines cross (edge and edge, construction line and edge or line, drawing axis and edge) also when the two lie in different parts of a large project.

## [0.4.0] - 2026-12-24

### Added
- `wangungis-automodel`, a command-line tool that finds the buildings of a classified point cloud, models each in LOD 1, 2 and 3 with colours from the points, and puts them into one project and one CityJSON file. Windows and doors are assumed from a facade style, not measured. It is built from source and not part of the release archives yet.
- **File > Export** opens a window that lists every format with what it holds and leaves out: glTF, 3D Tiles, CityJSON, CityGML, OBJ, 3MF and STL. Projects of several tiles can now pick glTF, 3MF and STL there too.
- `wangungis-automodel segment --footprints <file>` takes the outlines from a GeoJSON or Shapefile instead. The rule is fixed: a footprint with building points (class 6: 10 or more, on at least 10 % of its area) is always modelled and keeps its outline in every level; a footprint without them, and building points without a footprint, are skipped and counted. The CityJSON then holds the footprint as LOD 0, and all footprints are written to a `.lod0.geojson` with the reason of each skipped one.
- Footprints as a light layer (LOD 0): the footprint import window can bring a file in as a layer instead of buildings. It draws outlines and a see-through fill, at the height in the number field `ground_z` when there is one, and thousands of footprints load in a moment. The side panel shows, hides, zooms to and removes each layer. Layers are listed in `<project>.hew.footprints.json` beside the project; the project file itself does not change. They cannot be selected, snapped to or exported.
- **Zoom to selection** (Shift+Z, View menu, a button and a right-click item in the Outliner) frames what is selected, and scroll now zooms toward the point under the cursor, so a single building in a large model can be inspected up close.
- Compressed point clouds: `.laz` files can now be imported just like `.las`, with the same reprojection, classes, colours and cache.
- Point cloud colours: each cloud in the panel can be shown with the file's colours, by height, or by LAS class, and the class list shows each class's colour.
- Textures: **Texture…** in the Paint Bucket row loads a PNG or JPEG image (up to 8192 pixels a side and 64 MB) with its width and height in metres; with Select, a textured face shows fields to shift, rotate and scale the image. Textures are saved in the project and go into `.glb` exports, not into `.obj`, CityJSON or CityGML.
- Roof from points: with the Roof tool on a selected building block, **From points** fits the roof to the visible point clouds (building-class points first) or to a DSM GeoTIFF, shows the roof kind, heights, error and coverage with an outline, and **Apply** sets the wall height and roof as one undo step. On a rectangle the fit also chooses the direction: a gable ridge along the long or the short side, a shed rising toward any of the four sides. A mansard with a lower slope under 30 degrees is not suggested, so a flat roof with a lower strip along its edge is no longer read as one.
- Several levels of detail per building: **Make lower LODs** in Entity Info makes LOD 2 (windows, doors and recesses up to 0.5 m deep filled, no window or door labels left) and LOD 1 (the outline, courtyards kept, up to the mean roof height) from the detailed solid, as one undo step. The **LOD 1 2 3** buttons there switch one building, and View > Show LOD 1, 2, 3 or highest switches all of them; components show with the highest level. A lower level does not follow later edits: run the command again. Windows, doors and components go on the highest level only; adding one to a building whose highest level is LOD 2 makes that level LOD 3. A solid from elsewhere with unlabelled rectangular recesses up to 0.5 m deep counts as LOD 3. Copying a window or door keeps its paint and the scale of its frame.
- Facade tool, in the Building group of the toolbar: set the floor height, window size, depth, gap, wall margin and an optional door (presets House, Office, Shophouse), hover a wall to see every outline with the floor and opening counts, and click to cut them all, on that wall or on all walls, as one undo step. Openings that do not fit are skipped and counted; at most 5000 per click.
- Component library tool: window frames (one, two or four panes) and door leaves (solid, glazed, double) fitted into one opening or all of its kind, and balconies, canopies, sills, cornices (as wide as the wall) and columns placed on walls, level faces or the ground, with an outline under the pointer. A building with components is kept as one group; a frame or leaf follows its window or door when that is moved, copied or deleted. The Outliner names each by its kind.
- The Roof and Boolean tools say what to do on a building grouped with its components: undo adding them, or Explode the group.
- Window and Door tools, in the Building group of the toolbar: hover a vertical wall to see the opening, click to cut it, and type `width;height;sill;depth` (two to four values) to resize the one just made, or the next one. The opening snaps sideways to the middle of the wall, to the sides of other openings and to existing points. Each size is remembered while the app runs.
- Select a window or door by clicking its back face: Delete closes the wall, Move slides it along the wall (snapping to the middle and sides of the wall's other openings and to their sills), and C copies it, after which `3x` or `/3` makes a row. Entity Info shows its kind, width, height, sill and depth.
- CityJSON and CityGML export of buildings with components and several levels of detail: a building group is written as one `Building` holding each level (LOD 1, 2 and 3), whichever is on screen, and its balconies, columns, frames and other components as `BuildingInstallation`. What you hid yourself, or through a tag, stays out. On walls turned in plan, a component can overlap its wall by less than 1 mm after rounding; val3dity reports that as error 601 unless run with `--overlap_tol 0.001`.
- LOD3 export of windows and doors, in CityJSON and CityGML 2.0: a solid with at least one window or door is written as a `Building` with LOD 3, even without a class. Each window and door is its own `Window` or `Door` surface, a child of the wall surface (CityJSON) or a `bldg:opening` of the `bldg:WallSurface` (CityGML). Entity Info counts the windows and doors. Solids without openings are exported as before.
- The toolbar can be rearranged: drag the dotted grip in front of a group (Select, Draw, Modify, Building, Point cloud, History, Group, View) to another place or to a second or third row. Right-clicking a grip moves the group to a row without dragging, and View > Reset toolbar brings the default back. The layout is remembered per user in `~/.wangungis/toolbar`.
- Box selection with the Select tool: drag left to right to take what is wholly inside the box, right to left to also take what it touches; Shift adds. Esc or letting go outside the view cancels. One tile at a time, and the status bar says when others were left out.
- Group, Component and Explode are in the Edit menu, with Cmd/Ctrl+G (Group) and Cmd/Ctrl+Shift+G (Explode). A new group or component comes back selected. Grouping a 2D drawing now says why it cannot be done yet.
- Move works on the parts of a 2D drawing: click a corner, a line or a region and only that moves, staying on the drawing's plane, while the lines attached to it follow. With things selected first, Move takes all of them, from a base point anywhere, as one undo step.
- Move reshapes solids: click a corner, an edge or a face and only that moves, the faces around it following. A face that stops being flat is folded, so a line drawn across the top of a box and raised makes a gable roof. A move that would make the solid cross itself or join two corners is refused, and the part stays in hand.

### Changed
- 3D Tiles export keeps the colours of painted faces. Until now every building came out grey. Colours are written per vertex, so a city with thousands of them still draws in one go per tile.
- glTF, 3MF and STL export leaves out what is hidden, as the other formats do. A building with several levels of detail is written at the level on screen, not with all of them inside each other.
- A four-cornered outline within 1 cm of a rectangle (sides of at least 1 m), as surveyed footprints often are, is now roofed as that rectangle: a gable keeps both ends, and mansard and overhang are accepted. Flat roofs keep the exact outline.
- CityJSON and CityGML coordinates are written to 0.1 mm instead of 1 mm. On walls that are not parallel to the axes, rounding to 1 mm made val3dity reject some window frames of two or four panes (error 204). Points within 1 mm of each other still become one.
- Error messages now appear in the hint row at the bottom, across the full width of the window, and wrap when they are long. Before, a long one was cut off at the right edge of the status bar.
- Clicking a 2D drawing with Move now lifts the corner, line or region clicked, not the whole drawing. A single shape such as a rectangle or circle still moves whole when its inside is clicked; there is no gesture yet that moves several joined regions at once (copying with C still takes them all). Groups, components and open surfaces such as terrain move as a whole, as before.
- To move a whole solid, select it first (Space, click), then M. Clicking a solid with Move alone now takes the corner, edge or face under the cursor, where it used to take the solid. Inside an open component, where solids cannot be reshaped yet, that click is refused with a message; selecting first works there too.

## [0.3.0] - unreleased

### Added
- Sign-in screen redesigned: one calm column with the app icon, a one-line message, the consent box and two equal buttons with the Google and GitHub logos. Save and Export show only when there is work to save. The card scrolls in a small window, and "You need an internet connection to sign in" replaces the longer text in all 16 languages.
- Signing out and in again works after the app was updated: on macOS the old keychain entry is now always replaced, and a failed sign-out says so. Before, the app could say that the device was signed out because of another device.
- Eave overhang on rectangular roofs (Roof tool): type the ridge height and the overhang with a semicolon, for example `2.5;0.5`. Shed, gable, hip and mansard roofs extend past the walls on all four sides; flat roofs take none, and the slope must lift the roof at least 1 cm above the wall top. The underside is written as `OuterCeilingSurface` (CityJSON) and `bldg:OuterCeilingSurface` (CityGML), and Entity Info counts it. The overhang is stored as `wangungis.roof_overhang` (metres); a boolean drops it with the roof.
- Mansard roof on rectangular boxes (Roof tool, type `m`): a steep lower slope up to 70 % of the roof height, inset by 15 % of the short side, then a hip roof over the smaller rectangle. The proportions are fixed. CityGML `roofType` 1060. Other outlines (L, courtyard, any non-rectangle) are refused with a message, and so is a lower slope steeper than 80 degrees (roof height over 1.2 times the short side).
- 3D Tiles 1.1 export (File > Export 3D Tiles 1.1 (folder)): writes `tileset.json` and one `tiles/<i>_<j>.glb` per tile into an empty folder, placed on the WGS84 globe for Cesium and similar viewers. Needs a project CRS that is projected and in meters. Heights are ellipsoidal: the project's Z is taken as height above the WGS84 ellipsoid, with no geoid correction, so model heights given above sea level can float or sink by the geoid undulation. No textures, feature attributes or LOD levels yet.
- CityGML 2.0 export (File > Export, `CityGML 2.0 (.gml)`): the same solids, ids, LOD (1 or 2), coordinates, surface kinds (ground, wall, roof for buildings) and attributes as the CityJSON export, as XML with the project CRS. Ids that are not valid XML names are cleaned up, and the original id is kept in `gml:name`.
- Boolean tool (Boolean in the toolbar and the Tools menu): click the first solid, then the second, and the two become one solid. Type `u` for union (the default), `s` for subtract (the first minus the second) or `i` for intersect; the choice stays. The result must be one closed solid: an empty result, separate pieces and a cavity inside are refused with a message, as are solids in different tiles and solids inside a group or component (explode it first). The result keeps the first solid's attributes, tags and name; `wangungis.roof` is dropped because the shape changed, and `height_m` becomes the new height. One undo step brings both solids back. The two original solids are hidden, not deleted.
- File > Check model: a window that checks every solid for geometry errors and lists the problem ones with val3dity error codes (101 ring too short, 102 repeated point, 104 ring touches itself, 201 hole ring crossing another ring, 203 face not flat, 206, 207 and 208 hole errors, 301 to 307 shell errors such as an open or inside-out solid), a warning for a solid marked LOD 2 with no roof face, and a mark for solids an export would leave out. A button selects the solid. It re-checks by itself after each edit while open, up to 2000 solids; open surfaces are checked too; a solid too large to check exactly is flagged instead of guessed. It is a quick check and does not look for the shell crossing itself (306). After a change that leaves the project too big to re-check by itself, the window says the report is old.
- LOD2 CityJSON export: a solid with a roof (made by the Roof tool) is written with `"lod": "2"` (others stay `"1"`), and a `Building` with a roof gets `roofType` (CityGML codes: flat 1000, shed 1010, gable 1030, hip 1040). Ground, Roof and Wall surfaces come from one rule shared with Entity Info. A face with no area on the 1 mm grid leaves the whole solid out (counted in the status bar).
- Entity Info shows a "Surfaces" line for a `Building`: how many faces are ground, wall and roof.
- The Roof tool refuses a roof steeper than 80 degrees ("Use a lower roof height"), so every roof face stays a roof after the 1 mm rounding of the export. A solid with a roof now has `wangungis.lod` = 2.
- Roofs on any upright prism footprint, not only rectangles: L, T, U, H and plus shapes, any simple polygon, and courtyards (the walls of the courtyard get the roof edge too). The hip roof is the straight skeleton of the outline (ADR-016, new dependency `geo-straight-skeleton`), every face at the same slope, the highest point at the ridge height you give. A gable roof is the hip roof with every triangular end that can be a vertical gable turned into one; an end whose ridge would climb above the ridge height, or reach the end wall outside the edge, stays a hip end. The shed roof is one plane rising from the longest edge of the outline. The Roof tool takes these prisms now; a solid with a roof, a stepped top or a sloped side, or an outline that is not a simple polygon (or has an edge under 1 cm), is refused with a message.
- Roof tool: flat, shed, gable and hip roofs on rectangular boxes (Atap in the toolbar and the Tools menu). Click the top face, type the ridge height (or click a height); type `f`, `s`, `g`, `h` or `m` to choose the kind. The new solid keeps the box's attributes and gets `wangungis.roof`. One undo step. 
- Account and sign-in (ADR-015), only in official builds that carry the account settings; builds without them (development, forks) run without a login. On start the app checks the stored licence offline at once, then refreshes it in the background and again every 24 hours; a network error keeps the offline status.
- Lock screen when you are signed out, the offline sign-in has expired (7 days) or the device was signed out because the account was used on another device. It shows a short privacy notice with a link, an unchecked consent box for sending account data to a server outside Indonesia (UU PDP Article 56), and "Sign in with Google" or "Sign in with GitHub" (the buttons stay off until you tick the box). While locked, modelling is blocked, but Save and Export always work, from the lock screen and from the menu.
- A note in the status bar when the offline sign-in ends in less than 2 days.
- Help > Account: email, plan, offline-valid-until date, the device list with "Sign out this device" for the other devices (2 devices per account), "Export my data" (JSON), "Delete account" (asks you to type your email) and "Sign out".
- Release builds on tags now fail when the `WANGUNGIS_ACCOUNT_URL` or `WANGUNGIS_LICENCE_PUBKEY` repository variable is empty.
- Point clouds: show or hide each LAS class (ground, building, vegetation, ...) per cloud, saved with the project. Caches made before this are rebuilt once on first open.

### Fixed
- In a small window some toolbar buttons were out of reach. The toolbar is now one row that scrolls sideways with a mouse wheel, a trackpad or its scrollbar, and the buttons are grouped by kind with a separator between groups.

## [0.2.0] - unreleased

### Added
- Project coordinate system dialog (File > Project coordinate system): search EPSG codes, check that the CRS is projected and in metres, and set the project origin as E, N or as longitude, latitude. The first LAS of a new project opens the same dialog, prefilled from the LAS, instead of silently taking the origin. The status bar shows `EPSG:n` (name on hover) and the coordinates of the snapped point: E, N, Z in the project CRS plus latitude and longitude on WGS84.
- LAS reprojection: a LAS in a different CRS than the project (projected, geographic or in feet) is reprojected to the project CRS on import, X and Y only (heights are unchanged). A LAS in degrees begins a project in its UTM zone, suggested in the dialog. Caches are now kept per project CRS, and caches from earlier versions are rebuilt.
- Building footprint import (File > Import building footprints): GeoJSON (`.geojson`, `.json`) and Shapefile (`.shp` with `.dbf` and `.prj`). A window shows the file's CRS, the polygon count and how many were skipped, lets you choose the height (an attribute, or one fixed value; `2,5` is read as 2.5 m) and an ID field, and asks for an EPSG when the file names none. Each polygon becomes an LOD1 block from z = 0, with holes as courtyards, in one undo step. Every attribute of the file is kept on the building (`attr.<name>`), plus `lod`, `class`, `height_m` and `id`. The status bar says how many buildings were added and how many skipped, and why. A new project takes its CRS and origin from the file's data (the same dialog as a LAS); a project with a CRS reprojects the file to it; a project that has work but no CRS refuses the import.
- DXF import in the building footprint window (`.dxf`, ASCII or binary): every closed `LWPOLYLINE`, closed 2D `POLYLINE` (arcs from bulges are flattened) and `CIRCLE` in model space becomes one footprint with its layer as an attribute; everything else is skipped and counted. A DXF has no CRS, so you pick the EPSG. The window asks for the drawing unit (m, cm, mm, ft, in), prefilled from the file's `$INSUNITS`, and scales the drawing to metres.
- Entity Info panel: when exactly one object is selected, it lists the object's `wangungis` attributes, read-only.
- CityJSON 2.0 export (File > Export, `.city.json`), LOD1: one `Solid` per visible solid across all tiles (groups and component instances included, with their pose), in the project CRS (`referenceSystem`, 1 mm integer vertices, no duplicate or unused vertices). Objects with class `Building` become `Building` with Ground, Roof and Wall surfaces and `measuredHeight`; the file's `attr.<name>` attributes are kept; others are `GenericCityObject`. Open solids and ones that collapse on the 1 mm grid are left out and counted in the status bar. The export library can also write in another projected CRS. The `validate-lod` CI job now checks real exports with cjval and val3dity.
- Mesh exports (`.obj`, `.stl`, `.glb`, `.3mf`) of a project with a CRS now also write `<name>.prj` (the project CRS as WKT) and `<name>.<ext>.origin.json`, e.g. `city.obj.origin.json` (EPSG, origin, units and axes), so a GIS tool can place the model, which stays in project-local metres. CityJSON needs neither.
- STL, GLB and 3MF export now works for projects with more than one tile. These formats store f32, so precision is about 0.25 mm at 4 km from the origin and 4 mm at 50 km; OBJ and CityJSON keep full precision.
- GeoTIFF DEM import (File > Import DEM (GeoTIFF), `.tif` and `.tiff`): a single-band GeoTIFF (pixel is area or point, nodata, any EPSG or geographic CRS) becomes terrain, one open surface per tile with class `Terrain`, in one undo step. The window shows the file, its size and CRS, and a grid step that is filled in so the result stays within 500,000 triangles (the limit; a larger value is refused), with the triangle count and the distance between points. A project without a CRS asks for it first, suggested from the DEM; the origin is the middle of the DEM, z = 0. Heights are used as they are: no vertical datum change, and footprints stay at z = 0. The file is read on the UI thread, so a very large file stalls the window briefly.

- Native menu bar on macOS (system menu bar, with Cmd shortcuts) and Windows (window menu bar, with Ctrl shortcuts): File, Edit, View, Tools and Help, plus About, Language and Quit. On Linux the same menus are drawn inside the window. New shortcuts: Cmd/Ctrl+N (New) and Cmd/Ctrl+Q (Quit). Quit asks about unsaved changes first. An About window shows the version and the licence.
- Installers: a `.dmg` with `WangunGIS.app` for macOS (Apple Silicon), a per-user `.exe` setup for Windows (Start Menu shortcut, uninstaller, no admin rights) and a `.deb` for Ubuntu and Debian, built by CI next to the plain archives, each with a `.sha256`. They are not signed by a paid certificate, so macOS and Windows warn on first start; `docs/user/instalasi.md` shows how to open them.

### Changed
- The project name and the unsaved-changes dot are in the window title (for example `city.hew • — WangunGIS`), not in the toolbar, on macOS and Windows.
- On macOS and Windows, Undo, Redo, Cut, Copy, Paste and Select All from the menu or its shortcuts act on the text box you are typing in, not on the project.

### Removed
- `.gltf` export. It wrote binary GLB bytes under a text name, so the file was unreadable. `.glb` remains.

## [0.1.0] - unreleased

First pre-release for beta testing.

### Added
- Drawing tools: Line, Rectangle, Circle, Polygon, Arc, with typed dimensions and angles.
- Editing tools: Push/Pull (several objects at once, snap to existing heights, new-solid mode), Offset, Move, Rotate, Scale, Eraser, Follow Me.
- Copy during Move and Rotate, with copy counts (`x5`, `/5`).
- Guide lines (tape measure).
- Inference and snapping: endpoint, midpoint, edge, face, guide, parallel and perpendicular, with axis lock and labels.
- Groups and components, editable in place, with undo across open and close.
- Tags with visibility toggles, and an outliner panel.
- Paint bucket with solid colors, saved in the file and exported to `.glb`.
- Display units (m, mm, ft), remembered between sessions.
- LAS point cloud import with a progress window and cache, snapping to points, per-cloud point size, translation to align, and a slice box.
- Native `.hew` file format; export to `.obj`, `.stl`, `.glb` and `.3mf`.
- OS file dialogs, unsaved-changes prompts, and autosave with crash recovery.
- 16 UI languages (14 are machine-translated drafts), with embedded Noto fonts.
- Toolbar icons, standard view buttons (Top, Front, Right, Iso) and Zoom extents.
- The point cloud cache in `~/.wangungis/cache/` is trimmed to 5 GB at startup, oldest first; caches you open again count as recently used.
- CI workflow building release binaries for Linux, macOS (Apple Silicon) and Windows.

### Known limitations
See the "Known limitations" section of the [README](README.md).
