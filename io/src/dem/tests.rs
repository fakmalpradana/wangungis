use std::io::Cursor;

use proptest::prelude::*;
use tiff::encoder::colortype::{ColorType, Gray8, Gray16, Gray32Float, GrayI16, RGB8};
use tiff::encoder::{Compression, TiffEncoder};
use tiff::tags::Tag;
use wangungis_geo::Transformer;
use wangungis_scene::PROJECT_BOUND_M;

use super::*;

const EPSG_49S: u16 = 32749;

/// What a test file says besides its pixels.
#[derive(Clone)]
struct Geo {
    scale: Option<Vec<f64>>,
    tie: Option<Vec<f64>>,
    matrix: Option<Vec<f64>>,
    /// GeoKeyDirectory entries (key, value), short values only.
    keys: Vec<(u16, u16)>,
    nodata: Option<&'static str>,
}

fn geo(x: f64, y: f64, pixel: f64, keys: Vec<(u16, u16)>) -> Geo {
    Geo {
        scale: Some(vec![pixel, pixel, 0.0]),
        tie: Some(vec![0.0, 0.0, 0.0, x, y, 0.0]),
        matrix: None,
        keys,
        nodata: None,
    }
}

fn utm49s() -> Vec<(u16, u16)> {
    vec![(1025, 1), (3072, EPSG_49S)]
}

/// A GeoTIFF with `w` x `h` pixels of color type `C`.
fn encode<C: ColorType>(
    w: u32,
    h: u32,
    data: &[C::Inner],
    g: &Geo,
    compression: Compression,
    strip_rows: Option<u32>,
) -> Vec<u8>
where
    [C::Inner]: tiff::encoder::TiffValue,
{
    let mut buf = Cursor::new(Vec::new());
    let mut enc = TiffEncoder::new(&mut buf)
        .unwrap()
        .with_compression(compression);
    let mut img = enc.new_image::<C>(w, h).unwrap();
    if let Some(r) = strip_rows {
        img.rows_per_strip(r).unwrap();
    }
    let dir = img.encoder();
    if let Some(v) = &g.scale {
        dir.write_tag(Tag::ModelPixelScaleTag, &v[..]).unwrap();
    }
    if let Some(v) = &g.tie {
        dir.write_tag(Tag::ModelTiepointTag, &v[..]).unwrap();
    }
    if let Some(v) = &g.matrix {
        dir.write_tag(Tag::ModelTransformationTag, &v[..]).unwrap();
    }
    if !g.keys.is_empty() {
        let mut dirv = vec![1u16, 1, 0, g.keys.len() as u16];
        for (k, v) in &g.keys {
            dirv.extend([*k, 0, 1, *v]);
        }
        dir.write_tag(Tag::GeoKeyDirectoryTag, &dirv[..]).unwrap();
    }
    if let Some(n) = g.nodata {
        dir.write_tag(Tag::GdalNodata, n).unwrap();
    }
    img.write_data(data).unwrap();
    buf.into_inner()
}

fn f32_file(w: u32, h: u32, data: &[f32], g: &Geo) -> Vec<u8> {
    encode::<Gray32Float>(w, h, data, g, Compression::Uncompressed, None)
}

fn read(bytes: Vec<u8>) -> Result<Dem, DemError> {
    read_geotiff_from(Cursor::new(bytes))
}

fn project(epsg: u32, origin: [f64; 3]) -> ProjectOrigin {
    ProjectOrigin { epsg, origin }
}

fn crs(code: u32) -> Crs {
    Crs::from_epsg(code).unwrap()
}

/// World (project-local + tile center) xy of a patch vertex.
fn local(p: &TerrainPatch, k: u32) -> [f64; 3] {
    let c = p.tile.center();
    let v = p.positions[k as usize];
    [v[0] + c[0], v[1] + c[1], v[2]]
}

fn area(p: &TerrainPatch, t: [u32; 3]) -> f64 {
    let [a, b, c] = t.map(|k| local(p, k));
    ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0
}

fn triangles(patches: &[TerrainPatch]) -> usize {
    patches.iter().map(|p| p.triangles.len()).sum()
}

#[test]
fn f32_dem_reads_values_crs_and_pixel_centers() {
    let data = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
    let dem = read(f32_file(
        3,
        2,
        &data,
        &geo(430_000.0, 9_150_000.0, 10.0, utm49s()),
    ))
    .unwrap();
    assert_eq!((dem.width, dem.height), (3, 2));
    assert_eq!(dem.values, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    assert_eq!(dem.crs.as_ref().unwrap().epsg(), Some(32749));
    assert!(dem.crs_error.is_none());
    // PixelIsArea (key 1025 = 1): the first center is half a pixel in.
    assert_eq!(
        dem.transform,
        [430_005.0, 10.0, 0.0, 9_149_995.0, 0.0, -10.0]
    );
}

#[test]
fn i16_u8_u16_samples_widen_to_f64() {
    let g = geo(0.0, 0.0, 1.0, utm49s());
    let none = Compression::Uncompressed;
    let d = read(encode::<GrayI16>(2, 2, &[-5, 0, 7, 300], &g, none, None)).unwrap();
    assert_eq!(d.values, vec![-5.0, 0.0, 7.0, 300.0]);
    let d = read(encode::<Gray8>(2, 2, &[0, 1, 2, 255], &g, none, None)).unwrap();
    assert_eq!(d.values, vec![0.0, 1.0, 2.0, 255.0]);
    let d = read(encode::<Gray16>(2, 2, &[0, 1, 2, 65535], &g, none, None)).unwrap();
    assert_eq!(d.values, vec![0.0, 1.0, 2.0, 65535.0]);
}

#[test]
fn compression_and_strips_do_not_matter() {
    let data: Vec<f32> = (0..7 * 5).map(|k| k as f32 * 0.5).collect();
    let g = geo(0.0, 0.0, 1.0, utm49s());
    for c in [Compression::Lzw, Compression::Deflate(Default::default())] {
        let d = read(encode::<Gray32Float>(7, 5, &data, &g, c, Some(2))).unwrap();
        let want: Vec<f64> = data.iter().map(|v| f64::from(*v)).collect();
        assert_eq!(d.values, want);
    }
}

#[test]
fn pixel_is_point_has_no_half_pixel_shift() {
    let keys = vec![(1025, 2), (3072, EPSG_49S)];
    let d = read(f32_file(2, 2, &[0.0; 4], &geo(100.0, 200.0, 4.0, keys))).unwrap();
    assert_eq!(d.transform, [100.0, 4.0, 0.0, 200.0, 0.0, -4.0]);
    // No raster type key at all means PixelIsArea.
    let d = read(f32_file(
        2,
        2,
        &[0.0; 4],
        &geo(100.0, 200.0, 4.0, vec![(3072, EPSG_49S)]),
    ))
    .unwrap();
    assert_eq!(d.transform, [102.0, 4.0, 0.0, 198.0, 0.0, -4.0]);
}

#[test]
fn model_transformation_allows_rotation() {
    let mut g = geo(0.0, 0.0, 1.0, vec![(1025, 1), (3072, EPSG_49S)]);
    g.scale = None;
    g.tie = None;
    // x = 2c + 1r + 100, y = -1c - 3r + 50
    g.matrix = Some(vec![
        2.0, 1.0, 0.0, 100.0, //
        -1.0, -3.0, 0.0, 50.0, //
        0.0, 0.0, 0.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ]);
    let d = read(f32_file(2, 2, &[0.0; 4], &g)).unwrap();
    assert_eq!(d.transform, [101.5, 2.0, 1.0, 48.0, -1.0, -3.0]);
}

#[test]
fn nodata_matches_gdal_and_non_finite_is_nan() {
    let mut g = geo(0.0, 0.0, 1.0, utm49s());
    g.nodata = Some("-9999");
    let d = read(f32_file(2, 2, &[1.0, -9999.0, f32::NAN, f32::INFINITY], &g)).unwrap();
    assert_eq!(d.values[0], 1.0);
    assert!(d.values[1..].iter().all(|v| v.is_nan()));
    // A nodata that f32 cannot hold exactly is rounded to f32, as GDAL does.
    g.nodata = Some("-3.4e38");
    let d = read(f32_file(1, 2, &[-3.4e38, 0.0], &g)).unwrap();
    assert!(d.values[0].is_nan() && d.values[1].to_bits() == 0.0f64.to_bits());
    // Without a declared nodata, -9999 is data.
    g.nodata = None;
    let d = read(f32_file(1, 1, &[-9999.0], &g)).unwrap();
    assert_eq!(d.values[0], -9999.0);
    g.nodata = Some("abc");
    assert!(matches!(
        read(f32_file(1, 1, &[1.0], &g)),
        Err(DemError::Unreadable(_))
    ));
}

#[test]
fn georeference_errors() {
    let mut g = geo(0.0, 0.0, 1.0, utm49s());
    g.tie = None;
    assert_eq!(
        read(f32_file(2, 2, &[0.0; 4], &g)).unwrap_err(),
        DemError::NotGeoreferenced
    );
    let mut g = geo(0.0, 0.0, 1.0, utm49s());
    g.scale = None;
    assert_eq!(
        read(f32_file(2, 2, &[0.0; 4], &g)).unwrap_err(),
        DemError::NotGeoreferenced
    );
    // Two tiepoints are not one.
    let mut g = geo(0.0, 0.0, 1.0, utm49s());
    g.tie = Some(vec![0.0; 12]);
    assert_eq!(
        read(f32_file(2, 2, &[0.0; 4], &g)).unwrap_err(),
        DemError::NotGeoreferenced
    );
    let g = Geo {
        scale: None,
        tie: None,
        matrix: None,
        keys: utm49s(),
        nodata: None,
    };
    assert_eq!(
        read(f32_file(2, 2, &[0.0; 4], &g)).unwrap_err(),
        DemError::NotGeoreferenced
    );
}

#[test]
fn user_defined_unknown_and_absent_crs() {
    let d = read(f32_file(
        2,
        2,
        &[0.0; 4],
        &geo(0.0, 0.0, 1.0, vec![(3072, 32767)]),
    ))
    .unwrap();
    assert!(d.crs.is_none() && d.crs_error.is_some());
    let d = read(f32_file(
        2,
        2,
        &[0.0; 4],
        &geo(0.0, 0.0, 1.0, vec![(3072, 1)]),
    ))
    .unwrap();
    assert!(d.crs.is_none() && d.crs_error.is_some());
    let d = read(f32_file(2, 2, &[0.0; 4], &geo(0.0, 0.0, 1.0, vec![]))).unwrap();
    assert!(d.crs.is_none() && d.crs_error.is_none());
    let d = read(f32_file(
        2,
        2,
        &[0.0; 4],
        &geo(0.0, 0.0, 1.0, vec![(2048, 4326)]),
    ))
    .unwrap();
    assert_eq!(d.crs.unwrap().epsg(), Some(4326));
}

#[test]
fn several_bands_are_unsupported() {
    let g = geo(0.0, 0.0, 1.0, utm49s());
    let bytes = encode::<RGB8>(2, 2, &[0; 12], &g, Compression::Uncompressed, None);
    assert!(matches!(read(bytes), Err(DemError::Unsupported(_))));
}

#[test]
fn a_huge_header_is_refused_before_reading() {
    // 20000 x 20000 pixels in a few bytes: deflate of zeros is tiny, but the
    // refusal must not need the data at all.
    let w = 20_000u32;
    let g = geo(0.0, 0.0, 1.0, utm49s());
    let mut bytes = encode::<Gray8>(1, 1, &[0], &g, Compression::Uncompressed, None);
    // Patch ImageWidth/ImageLength (tags 256/257) of the one directory in place.
    let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let n = u16::from_le_bytes([bytes[ifd], bytes[ifd + 1]]) as usize;
    let mut patched = 0;
    for k in 0..n {
        let at = ifd + 2 + k * 12;
        let tag = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        if tag == 256 || tag == 257 {
            // Type SHORT or LONG: write as LONG.
            bytes[at + 2..at + 4].copy_from_slice(&4u16.to_le_bytes());
            bytes[at + 8..at + 12].copy_from_slice(&w.to_le_bytes());
            patched += 1;
        }
    }
    assert_eq!(patched, 2);
    assert_eq!(read(bytes).unwrap_err(), DemError::TooLarge);
}

fn dem(w: u32, h: u32, values: Vec<f64>, transform: [f64; 6]) -> Dem {
    Dem {
        width: w,
        height: h,
        values,
        transform,
        crs: None,
        crs_error: None,
    }
}

/// North-up, 1 m pixels, upper-left center at (x, y).
fn north_up(x: f64, y: f64) -> [f64; 6] {
    [x, 1.0, 0.0, y, 0.0, -1.0]
}

#[test]
fn same_epsg_gives_exact_local_coordinates_ccw() {
    let o = project(32749, [430_000.0, 9_150_000.0, 100.0]);
    let d = dem(
        3,
        3,
        (0..9).map(f64::from).collect(),
        north_up(430_010.0, 9_150_020.0),
    );
    let patches = terrain(&d, &crs(32749), &o, 1).unwrap();
    assert_eq!(patches.len(), 1);
    let p = &patches[0];
    assert_eq!(p.tile, TileKey::ORIGIN);
    assert_eq!(p.triangles.len(), 8);
    assert_eq!(p.positions.len(), 9);
    // Pixel (0, 0): local (10, 20), z = 0 - 100.
    assert!(p.positions.contains(&[10.0, 20.0, -100.0]));
    // Pixel (2, 2): local (12, 18), z = 8 - 100.
    assert!(p.positions.contains(&[12.0, 18.0, -92.0]));
    for t in &p.triangles {
        assert!(area(p, *t) > 0.0, "clockwise triangle");
    }
}

#[test]
fn other_utm_zone_matches_the_transformer() {
    let (from, to) = (crs(32749), crs(32748));
    let o = project(32748, [800_000.0, 9_150_000.0, 0.0]);
    let d = dem(
        2,
        2,
        vec![1.0, 2.0, 3.0, 4.0],
        north_up(166_000.0, 9_150_100.0),
    );
    let patches = terrain(&d, &from, &o, 1).unwrap();
    let mut want: Vec<[f64; 2]> = vec![
        [166_000.0, 9_150_100.0],
        [166_001.0, 9_150_100.0],
        [166_000.0, 9_150_099.0],
        [166_001.0, 9_150_099.0],
    ];
    Transformer::new(&from, &to).transform(&mut want).unwrap();
    let p = &patches[0];
    for w in want {
        let (x, y) = (w[0] - o.origin[0], w[1] - o.origin[1]);
        assert!(
            (0..p.positions.len() as u32).any(|k| {
                let l = local(p, k);
                l[0].to_bits() == x.to_bits() && l[1].to_bits() == y.to_bits()
            }),
            "no vertex at {x}, {y}"
        );
    }
}

#[test]
fn geographic_dem_is_reprojected() {
    // 0.001 degree pixels near Jakarta (UTM 48S), 4326 -> 32748.
    let (from, to) = (crs(4326), crs(32748));
    let o = project(32748, [700_000.0, 9_300_000.0, 0.0]);
    let d = dem(2, 2, vec![5.0; 4], north_up(106.8, -6.2));
    let d = Dem {
        transform: [106.8, 0.001, 0.0, -6.2, 0.0, -0.001],
        ..d
    };
    let patches = terrain(&d, &from, &o, 1).unwrap();
    let mut want = vec![[106.8, -6.2]];
    Transformer::new(&from, &to).transform(&mut want).unwrap();
    let p = &patches[0];
    let (x, y) = (want[0][0] - o.origin[0], want[0][1] - o.origin[1]);
    assert!((0..4).any(|k| {
        let l = local(p, k);
        l[0].to_bits() == x.to_bits()
            && l[1].to_bits() == y.to_bits()
            && l[2].to_bits() == 5.0f64.to_bits()
    }));
    assert_eq!(p.triangles.len(), 2);
}

#[test]
fn a_cell_with_three_valid_corners_is_one_triangle_and_two_is_none() {
    let o = project(32749, [0.0, 0.0, 0.0]);
    let n = f64::NAN;
    let from = crs(32749);
    for (vals, want) in [
        ([1.0, 2.0, 3.0, 4.0], 2),
        ([1.0, n, 3.0, 4.0], 1),
        ([n, 2.0, 3.0, 4.0], 1),
        ([1.0, 2.0, n, 4.0], 1),
        ([1.0, 2.0, 3.0, n], 1),
        ([1.0, n, n, 4.0], 0),
        ([n, n, n, 4.0], 0),
    ] {
        let d = dem(2, 2, vals.to_vec(), north_up(10.0, 10.0));
        let patches = terrain(&d, &from, &o, 1).unwrap();
        assert_eq!(triangles(&patches), want, "{vals:?}");
        for p in &patches {
            assert!(p.triangles.iter().all(|t| area(p, *t) > 0.0));
        }
    }
}

#[test]
fn step_always_keeps_the_last_row_and_column() {
    let o = project(32749, [0.0, 0.0, 0.0]);
    // 6 x 5 pixels, step 4: columns 0, 4, 5; rows 0, 4.
    let d = dem(6, 5, vec![1.0; 30], north_up(0.0, 4.0));
    let patches = terrain(&d, &crs(32749), &o, 4).unwrap();
    let p = &patches[0];
    assert_eq!(p.triangles.len(), 2 * 2);
    let xs: Vec<f64> = (0..p.positions.len() as u32)
        .map(|k| local(p, k)[0])
        .collect();
    let ys: Vec<f64> = (0..p.positions.len() as u32)
        .map(|k| local(p, k)[1])
        .collect();
    assert!(xs.contains(&5.0) && xs.contains(&4.0) && xs.contains(&0.0));
    assert!(ys.contains(&0.0) && ys.contains(&4.0));
    // Step 0 counts as 1.
    assert_eq!(
        triangles(&terrain(&d, &crs(32749), &o, 0).unwrap()),
        2 * 5 * 4
    );
}

#[test]
fn auto_step_is_the_smallest_that_fits() {
    let d = dem(101, 101, vec![0.0; 101 * 101], north_up(0.0, 0.0));
    assert_eq!(auto_step(&d, 20_000), 1);
    assert_eq!(auto_step(&d, 19_999), 2);
    for max in [50usize, 500, 5_000] {
        let s = auto_step(&d, max);
        assert!(triangle_count(101, 101, s) <= max);
        assert!(s == 1 || triangle_count(101, 101, s - 1) > max);
    }
    // Never zero, never an endless loop.
    assert_eq!(auto_step(&d, 0), 100);
}

#[test]
fn a_dem_over_a_tile_boundary_gives_two_patches() {
    let o = project(32749, [0.0, 0.0, 0.0]);
    // x from 495 to 505: the boundary between tile 0 and tile 1 is at 500.
    let d = dem(11, 2, vec![3.0; 22], north_up(495.0, 1.0));
    let patches = terrain(&d, &crs(32749), &o, 1).unwrap();
    let keys: Vec<_> = patches.iter().map(|p| p.tile).collect();
    assert_eq!(keys, vec![TileKey { i: 0, j: 0 }, TileKey { i: 1, j: 0 }]);
    assert_eq!(triangles(&patches), 20);
    for p in &patches {
        for t in &p.triangles {
            let c = (0..3).map(|k| local(p, t[k])[0]).sum::<f64>() / 3.0;
            assert_eq!(TileKey::of([c, 0.0]), p.tile);
        }
    }
    // Positions are relative to the tile center: tile 1 is centered on x = 1000.
    let right = &patches[1];
    assert!(
        right
            .positions
            .iter()
            .all(|v| (-505.0..=-495.0).contains(&v[0]))
    );
    assert!(
        right
            .positions
            .iter()
            .any(|v| v[0].to_bits() == (-495.0f64).to_bits())
    );
}

#[test]
fn out_of_project_refuses_the_whole_dem() {
    let o = project(32749, [0.0, 0.0, 0.0]);
    let mut v = vec![1.0; 4];
    let d = dem(2, 2, v.clone(), north_up(PROJECT_BOUND_M - 1.0, 0.0));
    assert!(terrain(&d, &crs(32749), &o, 1).is_ok());
    let d = dem(2, 2, v.clone(), north_up(PROJECT_BOUND_M - 0.5, 0.0));
    assert_eq!(
        terrain(&d, &crs(32749), &o, 1).unwrap_err(),
        DemError::OutOfProject
    );
    // Too high counts as well.
    v[3] = PROJECT_BOUND_M + 1.0;
    let d = dem(2, 2, v.clone(), north_up(0.0, 0.0));
    assert_eq!(
        terrain(&d, &crs(32749), &o, 1).unwrap_err(),
        DemError::OutOfProject
    );
    // A far-away sample that is NaN does not matter.
    v[3] = f64::NAN;
    let d = dem(2, 2, v, north_up(0.0, 0.0));
    assert!(terrain(&d, &crs(32749), &o, 1).is_ok());
}

#[test]
fn unusable_crs_pairs_are_refused() {
    let o = project(32749, [0.0, 0.0, 0.0]);
    let d = dem(2, 2, vec![0.0; 4], north_up(0.0, 0.0));
    // The project CRS must be projected in meters.
    let geographic = project(4326, [0.0; 3]);
    assert!(matches!(
        terrain(&d, &crs(32749), &geographic, 1),
        Err(DemError::Crs(_))
    ));
    // US survey feet are not meters.
    assert!(matches!(
        terrain(&d, &crs(2263), &o, 1),
        Err(DemError::Crs(_))
    ));
}

#[test]
fn nothing_valid_gives_no_patches() {
    let o = project(32749, [0.0, 0.0, 0.0]);
    let d = dem(3, 3, vec![f64::NAN; 9], north_up(0.0, 0.0));
    assert!(terrain(&d, &crs(32749), &o, 1).unwrap().is_empty());
    let d = dem(1, 5, vec![1.0; 5], north_up(0.0, 0.0));
    assert!(terrain(&d, &crs(32749), &o, 1).unwrap().is_empty());
}

#[test]
fn a_collapsed_grid_drops_its_triangles() {
    let o = project(32749, [0.0, 0.0, 0.0]);
    let mut d = dem(3, 3, vec![1.0; 9], north_up(0.0, 0.0));
    d.transform = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    assert!(terrain(&d, &crs(32749), &o, 1).unwrap().is_empty());
}

#[test]
fn rotated_and_mirrored_transforms_still_wind_ccw() {
    let o = project(32749, [0.0, 0.0, 0.0]);
    for t in [
        [0.0, 1.0, 0.0, 0.0, 0.0, 1.0],   // row axis points north
        [10.0, 0.0, 1.0, 10.0, 1.0, 0.0], // columns and rows swapped
        [0.0, 0.7, 0.7, 0.0, -0.7, 0.7],  // rotated
        [10.0, -1.0, 0.0, 0.0, 0.0, -1.0],
    ] {
        let d = dem(4, 4, vec![1.0; 16], t);
        let patches = terrain(&d, &crs(32749), &o, 1).unwrap();
        assert_eq!(triangles(&patches), 18);
        for p in &patches {
            assert!(p.triangles.iter().all(|tri| area(p, *tri) > 0.0));
        }
    }
}

proptest! {
    #[test]
    fn random_grids_give_valid_ccw_triangles_inside_the_footprint(
        w in 2u32..9,
        h in 2u32..9,
        cells in prop::collection::vec(prop::option::of(-50.0f64..500.0), 64),
        step in 1usize..4,
        x0 in -900.0f64..900.0,
        y0 in -900.0f64..900.0,
        px in 0.5f64..40.0,
        flip in any::<bool>(),
    ) {
        let n = (w * h) as usize;
        let values: Vec<f64> = cells[..n].iter().map(|v| v.unwrap_or(f64::NAN)).collect();
        let t = [x0, px, 0.0, y0, 0.0, if flip { px } else { -px }];
        let d = dem(w, h, values, t);
        let o = project(32749, [430_000.0, 9_150_000.0, 10.0]);
        // The same EPSG as the project: coordinates are the DEM's, minus the origin.
        let d = Dem { transform: [t[0] + 430_000.0, t[1], 0.0, t[3] + 9_150_000.0, 0.0, t[5]], ..d };
        let patches = terrain(&d, &crs(32749), &o, step).unwrap();
        let (xlo, xhi) = (x0.min(x0 + px * f64::from(w - 1)), x0.max(x0 + px * f64::from(w - 1)));
        let (ylo, yhi) = (y0.min(y0 + t[5] * f64::from(h - 1)), y0.max(y0 + t[5] * f64::from(h - 1)));
        let eps = 1e-6;
        for p in &patches {
            for tri in &p.triangles {
                prop_assert!(tri.iter().all(|k| (*k as usize) < p.positions.len()));
                prop_assert!(tri[0] != tri[1] && tri[1] != tri[2] && tri[0] != tri[2]);
                prop_assert!(area(p, *tri) >= MIN_TRIANGLE_AREA_M2);
                let c = tri.iter().map(|k| local(p, *k)).fold([0.0; 2], |s, v| [s[0] + v[0] / 3.0, s[1] + v[1] / 3.0]);
                // Within the tile square; a tie on the edge may go either way.
                let m = p.tile.center();
                prop_assert!((c[0] - m[0]).abs() <= 500.0 + 1e-6 && (c[1] - m[1]).abs() <= 500.0 + 1e-6);
            }
            for k in 0..p.positions.len() as u32 {
                let v = local(p, k);
                prop_assert!(v[0] >= xlo - eps && v[0] <= xhi + eps);
                prop_assert!(v[1] >= ylo - eps && v[1] <= yhi + eps);
                prop_assert!(v[2] >= -50.0 - 10.0 - eps && v[2] <= 500.0 - 10.0 + eps);
            }
            // Every vertex is used.
            let mut used = vec![false; p.positions.len()];
            for tri in &p.triangles { for k in tri { used[*k as usize] = true; } }
            prop_assert!(used.iter().all(|u| *u));
        }
        if step == 1 {
            let full = (0..(w - 1) as usize).flat_map(|i| (0..(h - 1) as usize).map(move |j| (i, j)));
            let valid = |i: usize, j: usize| d.values[j * w as usize + i].is_finite();
            let want: usize = full.map(|(i, j)| {
                match [valid(i, j), valid(i + 1, j), valid(i + 1, j + 1), valid(i, j + 1)].iter().filter(|b| **b).count() {
                    4 => 2, 3 => 1, _ => 0,
                }
            }).sum();
            prop_assert_eq!(triangles(&patches), want);
        }
    }
}

/// `cargo test --release -p wangungis-io --lib dem::tests::terrain_speed -- --ignored --nocapture`
#[test]
#[ignore]
fn terrain_speed() {
    // 4000 x 4000 DEM (16 million pixels) in UTM 49S, into a UTM 48S project.
    let (w, h) = (4000u32, 4000u32);
    let values = (0..w as usize * h as usize)
        .map(|k| (k % 97) as f64)
        .collect();
    let d = dem(w, h, values, [166_000.0, 2.0, 0.0, 9_150_000.0, 0.0, -2.0]);
    let o = project(32748, [800_000.0, 9_150_000.0, 0.0]);
    let step = auto_step(&d, DEM_MAX_TRIANGLES);
    let t = std::time::Instant::now();
    let patches = terrain(&d, &crs(32749), &o, step).unwrap();
    eprintln!(
        "terrain: step {step}, {} triangles in {} patches, {:.2} s",
        triangles(&patches),
        patches.len(),
        t.elapsed().as_secs_f64()
    );
}

fn keys_file(keys: Vec<(u16, u16)>) -> Result<Dem, DemError> {
    read(f32_file(2, 2, &[0.0; 4], &geo(0.0, 0.0, 1.0, keys)))
}

#[test]
fn model_type_decides_which_crs_key_counts() {
    // Projected model with only a geographic key: no fallback.
    let d = keys_file(vec![(1024, 1), (2048, 4326)]).unwrap();
    assert!(d.crs.is_none() && d.crs_error.is_some());
    // Projected model with a user-defined projection.
    let d = keys_file(vec![(1024, 1), (3072, 32767), (2048, 4326)]).unwrap();
    assert!(d.crs.is_none() && d.crs_error.is_some());
    // Projected model with a real code.
    let d = keys_file(vec![(1024, 1), (3072, EPSG_49S), (2048, 4326)]).unwrap();
    assert_eq!(d.crs.unwrap().epsg(), Some(32749));
    // Geocentric and user-defined models.
    for m in [3, 32767] {
        let d = keys_file(vec![(1024, m), (3072, EPSG_49S)]).unwrap();
        assert!(d.crs.is_none() && d.crs_error.is_some());
    }
    // Geographic model uses 2048.
    let d = keys_file(vec![(1024, 2), (2048, 4326)]).unwrap();
    assert_eq!(d.crs.unwrap().epsg(), Some(4326));
}

#[test]
fn a_truncated_geokey_directory_does_not_panic() {
    let mut g = geo(0.0, 0.0, 1.0, vec![]);
    let mut try_dir = |dir: Vec<u16>| read(encode_raw_keys(&mut g, dir));
    // Too short to hold a header, or fewer entries than the header says.
    assert!(matches!(try_dir(vec![1, 1]), Err(DemError::Unreadable(_))));
    assert!(matches!(
        try_dir(vec![1, 1, 0, 2, 3072, 0, 1, EPSG_49S]),
        Err(DemError::Unreadable(_))
    ));
    // Exactly enough.
    let d = try_dir(vec![1, 1, 0, 1, 3072, 0, 1, EPSG_49S]).unwrap();
    assert_eq!(d.crs.unwrap().epsg(), Some(32749));
}

/// A float file whose GeoKeyDirectory is exactly `dir`.
fn encode_raw_keys(g: &mut Geo, dir: Vec<u16>) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    let mut enc = TiffEncoder::new(&mut buf).unwrap();
    let mut img = enc.new_image::<Gray32Float>(2, 2).unwrap();
    let d = img.encoder();
    d.write_tag(Tag::ModelPixelScaleTag, &[1.0f64, 1.0, 0.0][..])
        .unwrap();
    d.write_tag(
        Tag::ModelTiepointTag,
        &[0.0f64, 0.0, 0.0, 0.0, 0.0, 0.0][..],
    )
    .unwrap();
    d.write_tag(Tag::GeoKeyDirectoryTag, &dir[..]).unwrap();
    img.write_data(&[0.0f32; 4]).unwrap();
    let _ = g;
    buf.into_inner()
}

#[test]
fn south_up_and_singular_transforms() {
    // Negative ScaleY in the tag: positive y scale, rows go north.
    let mut g = geo(100.0, 200.0, 1.0, utm49s());
    g.scale = Some(vec![2.0, -3.0, 0.0]);
    let d = read(f32_file(2, 2, &[0.0; 4], &g)).unwrap();
    assert_eq!(d.transform, [101.0, 2.0, 0.0, 200.0 + 0.5 * 3.0, 0.0, 3.0]);
    let o = project(32749, [0.0, 0.0, 0.0]);
    let d = Dem {
        crs: None,
        ..dem(3, 3, vec![1.0; 9], d.transform)
    };
    let patches = terrain(&d, &crs(32749), &o, 1).unwrap();
    assert_eq!(triangles(&patches), 8);
    assert!(
        patches
            .iter()
            .all(|p| p.triangles.iter().all(|t| area(p, *t) > 0.0))
    );
    // An all-zero ModelTransformation, and a zero scale.
    let mut g = geo(0.0, 0.0, 1.0, utm49s());
    g.scale = None;
    g.tie = None;
    g.matrix = Some(vec![0.0; 16]);
    assert_eq!(
        read(f32_file(2, 2, &[0.0; 4], &g)).unwrap_err(),
        DemError::NotGeoreferenced
    );
    let mut g = geo(0.0, 0.0, 1.0, utm49s());
    g.scale = Some(vec![0.0, 1.0, 0.0]);
    assert_eq!(
        read(f32_file(2, 2, &[0.0; 4], &g)).unwrap_err(),
        DemError::NotGeoreferenced
    );
}

#[test]
fn a_tiepoint_not_at_the_origin_shifts_the_grid() {
    // Raster (I, J) = (2, 3) is at (1000, 2000); scale 10 m.
    for (raster_type, half) in [(1u16, 0.5), (2, 0.0)] {
        let mut g = geo(0.0, 0.0, 10.0, vec![(1025, raster_type), (3072, EPSG_49S)]);
        g.tie = Some(vec![2.0, 3.0, 0.0, 1000.0, 2000.0, 0.0]);
        let d = read(f32_file(2, 2, &[0.0; 4], &g)).unwrap();
        assert_eq!(
            d.transform,
            [
                1000.0 + (half - 2.0) * 10.0,
                10.0,
                0.0,
                2000.0 - (half - 3.0) * 10.0,
                0.0,
                -10.0
            ]
        );
    }
}

#[test]
fn nodata_zero_matches_negative_zero() {
    let mut g = geo(0.0, 0.0, 1.0, utm49s());
    g.nodata = Some("0");
    let d = read(f32_file(1, 3, &[-0.0, 0.0, 1.0], &g)).unwrap();
    assert!(d.values[0].is_nan() && d.values[1].is_nan());
    assert_eq!(d.values[2], 1.0);
}

#[test]
fn sample_count_matches_samples() {
    for n in 0..40 {
        for step in 1..45 {
            assert_eq!(sample_count(n, step), samples(n, step).len(), "{n} {step}");
        }
    }
}

#[test]
fn a_strip_larger_than_the_image_does_not_inflate_the_result() {
    // A 1 x 1 image whose directory claims 40000 x 40000 tiles is caught by the
    // limits (the decoding buffer follows the true pixel count).
    let g = geo(0.0, 0.0, 1.0, utm49s());
    let mut bytes = encode::<Gray8>(1, 1, &[0], &g, Compression::Uncompressed, None);
    let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let n = u16::from_le_bytes([bytes[ifd], bytes[ifd + 1]]) as usize;
    for k in 0..n {
        let at = ifd + 2 + k * 12;
        // RowsPerStrip (278): claim a huge strip.
        if u16::from_le_bytes([bytes[at], bytes[at + 1]]) == 278 {
            bytes[at + 2..at + 4].copy_from_slice(&4u16.to_le_bytes());
            bytes[at + 8..at + 12].copy_from_slice(&u32::MAX.to_le_bytes());
        }
    }
    // Either the decoder clamps the strip to the image (and reads it) or it errors; it must not allocate gigabytes.
    assert!(read(bytes).map_or(true, |d| d.values.len() == 1));
}
