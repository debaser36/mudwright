use super::*;

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect2d {
    Rect2d::new(Vec2::new(x0, y0), Vec2::new(x1, y1))
}

const WHITE: [u8; 4] = [255; 4];

#[test]
fn quads_with_the_same_texture_and_clip_share_one_batch() {
    let mut list = DrawList2d::new();
    let image = Texture2d::Image(Image2dHandle::new(0, 0));
    list.quad(rect(0.0, 0.0, 8.0, 12.0), Rect2d::UNIT, WHITE, image);
    list.quad(rect(8.0, 0.0, 16.0, 12.0), Rect2d::UNIT, WHITE, image);
    assert_eq!(list.vertices().len(), 8);
    assert_eq!(list.indices(), &[0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7]);
    assert_eq!(
        list.batches(),
        &[Batch2d {
            texture: image,
            clip: None,
            indices: 0..12,
        }]
    );
    // The second quad's corners, clockwise from the top left, with the uv stretched across.
    let v = &list.vertices()[4..];
    assert_eq!(v[0].position, Vec2::new(8.0, 0.0));
    assert_eq!(v[2].position, Vec2::new(16.0, 12.0));
    assert_eq!(v[1].uv, Vec2::new(1.0, 0.0));
    assert_eq!(v[3].uv, Vec2::new(0.0, 1.0));
}

#[test]
fn a_new_texture_or_clip_starts_a_batch_in_draw_order() {
    let mut list = DrawList2d::new();
    let clip = Some(rect(0.0, 0.0, 4.0, 4.0));
    list.quad(
        rect(0.0, 0.0, 1.0, 1.0),
        Rect2d::UNIT,
        WHITE,
        Texture2d::None,
    );
    list.set_clip(clip);
    list.quad(
        rect(0.0, 0.0, 1.0, 1.0),
        Rect2d::UNIT,
        WHITE,
        Texture2d::None,
    );
    let texture = Texture2d::Texture(TextureHandle::new(3, 1));
    list.quad(rect(0.0, 0.0, 1.0, 1.0), Rect2d::UNIT, WHITE, texture);
    list.set_clip(None);
    list.quad(
        rect(0.0, 0.0, 1.0, 1.0),
        Rect2d::UNIT,
        WHITE,
        Texture2d::None,
    );
    let batches: Vec<_> = list
        .batches()
        .iter()
        .map(|b| (b.texture, b.clip, b.indices.clone()))
        .collect();
    assert_eq!(
        batches,
        [
            (Texture2d::None, None, 0..6),
            (Texture2d::None, clip, 6..12),
            (texture, clip, 12..18),
            (Texture2d::None, None, 18..24),
        ]
    );
}

#[test]
fn meshes_are_offset_into_the_list_and_bad_ones_are_refused() {
    let vertex = |x: f32| Vertex2d {
        position: Vec2::new(x, 0.0),
        uv: Vec2::ZERO,
        color: WHITE,
    };
    let mut list = DrawList2d::new();
    list.quad(
        rect(0.0, 0.0, 1.0, 1.0),
        Rect2d::UNIT,
        WHITE,
        Texture2d::None,
    );
    let triangle = [vertex(0.0), vertex(1.0), vertex(2.0)];
    assert!(list.mesh(&triangle, &[2, 1, 0], Texture2d::None));
    assert_eq!(&list.indices()[6..], &[6, 5, 4]);
    assert_eq!(
        list.batches().len(),
        1,
        "same texture and clip continue the batch"
    );

    assert!(
        !list.mesh(&triangle, &[0, 1, 3], Texture2d::None),
        "index out of range"
    );
    assert!(
        !list.mesh(&triangle, &[0, 1], Texture2d::None),
        "not whole triangles"
    );
    assert_eq!(list.indices().len(), 9);
    assert_eq!(list.vertices().len(), 7);

    assert!(
        list.mesh(&triangle, &[], Texture2d::None),
        "an empty mesh draws nothing"
    );
    assert_eq!(list.vertices().len(), 7);
    assert!(DrawList2d::new().is_empty());
    assert!(!list.is_empty());
}

#[test]
fn vertices_pack_position_uv_and_color() {
    let v = Vertex2d {
        position: Vec2::new(1.5, -2.0),
        uv: Vec2::new(0.25, 1.0),
        color: [1, 2, 3, 4],
    };
    let bytes = v.bytes();
    assert_eq!(&bytes[0..4], &1.5f32.to_le_bytes());
    assert_eq!(&bytes[4..8], &(-2.0f32).to_le_bytes());
    assert_eq!(&bytes[8..12], &0.25f32.to_le_bytes());
    assert_eq!(&bytes[12..16], &1.0f32.to_le_bytes());
    assert_eq!(&bytes[16..], &[1, 2, 3, 4]);
}

#[test]
fn clips_round_to_whole_pixels_inside_the_output() {
    let size = (640, 360);
    assert_eq!(scissor(None, size), Some([0, 0, 640, 360]));
    assert_eq!(
        scissor(Some(rect(10.4, 20.6, 100.5, 50.0)), size),
        Some([10, 21, 91, 29])
    );
    assert_eq!(
        scissor(Some(rect(-50.0, -10.0, 1000.0, 400.0)), size),
        Some([0, 0, 640, 360])
    );
    assert_eq!(scissor(Some(rect(700.0, 0.0, 800.0, 10.0)), size), None);
    assert_eq!(scissor(Some(rect(10.0, 10.0, 10.2, 50.0)), size), None);
    assert_eq!(scissor(Some(rect(f32::NAN, 0.0, 10.0, 10.0)), size), None);
}
