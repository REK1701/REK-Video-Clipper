use filmcraft_geom::{Affine, Vec2};
use filmcraft_project::graphic::new_text_layer;
use filmcraft_project::{EffectInstance, Param, ParamValue};
use filmcraft_time::Tick;

use crate::graphic_clip::render_graphic_layers;
use crate::image::Image;

const W: usize = 640;
const H: usize = 360;

fn set(e: &mut EffectInstance, id: &str, v: ParamValue) {
    e.params.insert(id.into(), Param::new(v));
}

fn title(text: &str, three_d: bool) -> EffectInstance {
    let mut e = new_text_layer(text, Vec2::new(320.0, 220.0), 140.0);
    set(&mut e, "align", ParamValue::Choice(1));
    set(&mut e, "three_d", ParamValue::Bool(three_d));
    e
}

fn draw(e: &EffectInstance) -> Image {
    let mut img = Image::new(W, H);
    render_graphic_layers(std::slice::from_ref(e), Tick::ZERO, (W as u32, H as u32), &Affine::IDENTITY, &mut img);
    img
}

/// Bounds of the pixels with alpha above a half.
fn ink_bounds(img: &Image) -> Option<[usize; 4]> {
    let mut b: Option<[usize; 4]> = None;
    for (i, p) in img.px.as_chunks::<4>().0.iter().enumerate() {
        if p[3] > 0.5 {
            let (x, y) = (i % img.w, i / img.w);
            let r = b.get_or_insert([x, y, x, y]);
            *r = [r[0].min(x), r[1].min(y), r[2].max(x), r[3].max(y)];
        }
    }
    b
}

fn ink(img: &Image) -> f32 {
    img.px.as_chunks::<4>().0.iter().map(|p| p[3]).sum()
}

fn light_of(img: &Image) -> f32 {
    img.px.as_chunks::<4>().0.iter().map(|p| p[0] + p[1] + p[2]).sum()
}

#[test]
fn facing_the_viewer_the_front_faces_lie_where_flat_text_does() {
    let flat = ink_bounds(&draw(&title("HIT", false))).unwrap();
    let mut e = title("HIT", true);
    // no perspective: nothing of the sides shows round the fronts
    set(&mut e, "d3_perspective", ParamValue::Float(0.0));
    let solid = ink_bounds(&draw(&e)).unwrap();
    for (a, b) in flat.iter().zip(&solid) {
        assert!(a.abs_diff(*b) <= 2, "{flat:?} {solid:?}");
    }
}

#[test]
fn turning_shows_the_sides() {
    let straight = draw(&title("I", true));
    let mut e = title("I", true);
    set(&mut e, "d3_depth", ParamValue::Float(80.0));
    set(&mut e, "d3_swivel", ParamValue::Float(35.0));
    let turned = draw(&e);
    let width = |i: &Image| ink_bounds(i).map(|b| b[2] - b[0]).unwrap();
    assert!(width(&turned) > width(&straight) + 15, "{} {}", width(&turned), width(&straight));
}

#[test]
fn perspective_and_the_view_point_show_the_undersides() {
    let mut e = title("HIT", true);
    set(&mut e, "d3_depth", ParamValue::Float(120.0));
    set(&mut e, "d3_perspective", ParamValue::Float(60.0));
    set(&mut e, "d3_view_y", ParamValue::Float(0.0));
    let level = ink_bounds(&draw(&e)).unwrap();
    set(&mut e, "d3_view_y", ParamValue::Float(200.0));
    let below = ink_bounds(&draw(&e)).unwrap();
    assert!(below[3] > level[3] + 8, "{level:?} {below:?}");
}

#[test]
fn the_lights_light_it() {
    let mut e = title("HIT", true);
    let lit = light_of(&draw(&e));
    for id in ["d3_light_strength", "d3_light2_strength"] {
        set(&mut e, id, ParamValue::Float(0.0));
    }
    let ambient = light_of(&draw(&e));
    set(&mut e, "d3_ambient", ParamValue::Float(0.0));
    let dark = draw(&e);
    assert!(lit > ambient * 1.5 && ambient > 0.0, "{lit} {ambient}");
    assert_eq!(light_of(&dark), 0.0);
    assert!(ink(&dark) > 100.0, "unlit letters are black, not gone");
}

#[test]
fn colors_shadow_opacity_and_a_characters_own_fill() {
    let mut e = title("II", true);
    set(&mut e, "d3_front_color", ParamValue::Color([1.0, 0.0, 0.0, 1.0]));
    set(&mut e, "d3_bevel", ParamValue::Choice(0));
    set(&mut e, "d3_perspective", ParamValue::Float(0.0));
    let img = draw(&e);
    let (r, g): (f32, f32) = img.px.as_chunks::<4>().0.iter().fold((0.0, 0.0), |a, p| (a.0 + p[0], a.1 + p[1]));
    assert!(r > 100.0 && g < r * 0.2, "{r} {g}");
    // the second character keeps a fill of its own on its front
    e.layer.get_or_insert_with(Default::default).runs = vec![filmcraft_project::graphic_design::StyleRun {
        start: 1,
        end: 2,
        style: filmcraft_project::graphic_design::CharStyle { fill: Some([0.0, 1.0, 0.0, 1.0]), ..Default::default() },
    }];
    let two = draw(&e);
    assert!(two.px.as_chunks::<4>().0.iter().map(|p| p[1]).sum::<f32>() > r * 0.3);
    let plain = ink(&img);
    set(&mut e, "shadow", ParamValue::Bool(true));
    set(&mut e, "shadow_distance", ParamValue::Float(30.0));
    assert!(ink(&draw(&e)) > plain * 1.2, "the letters cast the shadow");
    set(&mut e, "shadow", ParamValue::Bool(false));
    set(&mut e, "opacity", ParamValue::Float(50.0));
    assert!((ink(&draw(&e)) - plain * 0.5).abs() < plain * 0.02);
}

#[test]
fn hostile_settings_do_not_panic() {
    let extremes: &[(&str, ParamValue)] = &[
        ("size", ParamValue::Float(2000.0)),
        ("size", ParamValue::Float(0.1)),
        ("scale", ParamValue::Float(0.0)),
        ("scale", ParamValue::Float(100_000.0)),
        ("d3_depth", ParamValue::Float(0.0)),
        ("d3_depth", ParamValue::Float(2000.0)),
        ("d3_bevel_size", ParamValue::Float(200.0)),
        ("d3_perspective", ParamValue::Float(120.0)),
        ("d3_view_x", ParamValue::Float(-500.0)),
        ("d3_swivel", ParamValue::Float(90.0)),
        ("d3_tilt", ParamValue::Float(179.0)),
        ("d3_roughness", ParamValue::Float(0.0)),
        ("rotation", ParamValue::Float(1e12)),
        ("position", ParamValue::Vec2(Vec2::new(1e9, -1e9))),
        ("text", ParamValue::Text(String::new())),
        ("text", ParamValue::Text("   \n\t ".into())),
        ("text", ParamValue::Text("日本語 مرحبا 😀 e\u{301}".into())),
        ("box_width", ParamValue::Float(1.0)),
    ];
    for (id, v) in extremes {
        for bevel in [1, 3] {
            let mut e = title("Ag&8", true);
            set(&mut e, "d3_bevel", ParamValue::Choice(bevel));
            set(&mut e, "underline", ParamValue::Bool(true));
            set(&mut e, id, v.clone());
            let img = draw(&e);
            assert!(img.px.iter().all(|v| v.is_finite()), "{id} {v:?}");
        }
    }
    // too much text for solids is drawn flat rather than not at all
    let mut e = title(&"M".repeat(2500), true);
    set(&mut e, "size", ParamValue::Float(10.0));
    assert!(ink(&draw(&e)) > 100.0);
}

#[test]
fn letters_fly_in_and_end_where_a_still_title_is() {
    let still = draw(&title("HIT", true));
    let mut e = title("HIT", true);
    set(&mut e, "d3_from_y", ParamValue::Float(-300.0));
    set(&mut e, "d3_from_opacity", ParamValue::Float(0.0));
    set(&mut e, "d3_stagger", ParamValue::Float(60.0));
    // arrived: the very same picture
    assert_eq!(draw(&e).px, still.px);
    set(&mut e, "d3_progress", ParamValue::Float(0.0));
    assert_eq!(ink(&draw(&e)), 0.0, "invisible at the start");
    set(&mut e, "d3_progress", ParamValue::Float(55.0));
    let half = draw(&e);
    assert!(ink(&half) > 100.0 && ink(&half) < ink(&still) * 0.95, "{} {}", ink(&half), ink(&still));
    assert!(ink_bounds(&half).unwrap()[1] < ink_bounds(&still).unwrap()[1], "still above its place");
}

#[test]
fn the_title_moves_away_and_what_passes_the_camera_is_cut_off() {
    let width = |i: &Image| ink_bounds(i).map(|b| b[2] - b[0]).unwrap();
    let mut e = title("HIT", true);
    let rest = width(&draw(&e));
    set(&mut e, "d3_distance", ParamValue::Float(500.0));
    assert!(width(&draw(&e)) < rest * 3 / 4);
    set(&mut e, "d3_distance", ParamValue::Float(-200.0));
    assert!(width(&draw(&e)) > rest);
    // all the way past the camera: nothing, and no trouble
    set(&mut e, "d3_distance", ParamValue::Float(-5000.0));
    assert_eq!(ink(&draw(&e)), 0.0);
    // letters turning as they cross the camera
    let mut e = title("HIT", true);
    set(&mut e, "d3_from_z", ParamValue::Float(-900.0));
    set(&mut e, "d3_from_swivel", ParamValue::Float(400.0));
    set(&mut e, "d3_scatter", ParamValue::Float(300.0));
    set(&mut e, "d3_scatter_turn", ParamValue::Float(180.0));
    for p in [0.0, 12.0, 30.0, 47.0, 80.0] {
        set(&mut e, "d3_progress", ParamValue::Float(p));
        assert!(draw(&e).px.iter().all(|v| v.is_finite() && (-0.001..=1.001).contains(v)), "{p}");
    }
}

/// How much the colour changes from pixel to pixel across the letters: a texture makes it vary.
fn grain(img: &Image) -> f32 {
    let px = img.px.as_chunks::<4>().0;
    let mut sum = 0.0;
    for (i, p) in px.iter().enumerate().skip(1) {
        if let Some(q) = px.get(i - 1)
            && p[3] > 0.99
            && q[3] > 0.99
        {
            sum += (0..3).map(|c| (p[c] - q[c]).abs()).sum::<f32>();
        }
    }
    sum
}

#[test]
fn a_texture_lies_over_the_letters_and_none_leaves_them_plain() {
    let plain = draw(&title("HIT", true));
    let mut e = title("HIT", true);
    set(&mut e, "d3_texture", ParamValue::Choice(1));
    let rusty = draw(&e);
    assert!(grain(&rusty) > grain(&plain) * 1.3, "{} {}", grain(&rusty), grain(&plain));
    // the same letters, only their surface changed
    assert_eq!(ink_bounds(&rusty), ink_bounds(&plain));
    // none of it: the colours alone
    set(&mut e, "d3_texture_amount", ParamValue::Float(0.0));
    assert_eq!(draw(&e).px, plain.px);
    // every built-in texture draws, and a stored index past the list is held to it
    for i in [14, 19, 20, 999] {
        set(&mut e, "d3_texture", ParamValue::Choice(i));
        set(&mut e, "d3_texture_amount", ParamValue::Float(100.0));
        set(&mut e, "d3_texture_scale", ParamValue::Float(if i == 999 { 1.0 } else { 250.0 }));
        assert!(ink(&draw(&e)) > 0.0, "{i}");
    }
}

#[test]
fn metal_mirrors_the_studio_and_changes_the_letters_look() {
    let mut e = title("HIT", true);
    set(&mut e, "d3_tilt", ParamValue::Float(20.0));
    let plain = draw(&e);
    set(&mut e, "d3_metal", ParamValue::Float(100.0));
    set(&mut e, "d3_roughness", ParamValue::Float(10.0));
    let metal = draw(&e);
    assert_eq!(ink_bounds(&metal), ink_bounds(&plain));
    assert!((light_of(&metal) - light_of(&plain)).abs() > light_of(&plain) * 0.05, "{} {}", light_of(&metal), light_of(&plain));
    assert!(metal.px.iter().all(|v| v.is_finite() && *v <= 1.0 + 1e-4));
}
