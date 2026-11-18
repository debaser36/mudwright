// The luminance histogram of automatic exposure (ENG-REN, Exposure): bins each pixel of the
// 3D image by its log2 luminance as LuminanceHistogram::add does.

const BINS: u32 = 128u;
const LOG2_MIN: f32 = -8.0;
const LOG2_MAX: f32 = 16.0;

@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> histogram: array<atomic<u32>, BINS>;

var<workgroup> local: array<atomic<u32>, BINS>;

fn bin(luminance: f32) -> u32 {
    // A NaN fails the comparison and counts in bin 0, as zero and negative values do.
    if !(luminance > 0.0) {
        return 0u;
    }
    let at = (log2(luminance) - LOG2_MIN) * f32(BINS) / (LOG2_MAX - LOG2_MIN);
    return u32(clamp(at, 0.0, f32(BINS - 1u)));
}

@compute @workgroup_size(16, 16, 1)
fn main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    if index < BINS {
        atomicStore(&local[index], 0u);
    }
    workgroupBarrier();
    let size = textureDimensions(image);
    if id.x < size.x && id.y < size.y {
        let rgb = textureLoad(image, vec2<i32>(id.xy), 0).rgb;
        let luminance = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        atomicAdd(&local[bin(luminance)], 1u);
    }
    workgroupBarrier();
    if index < BINS {
        let n = atomicLoad(&local[index]);
        if n > 0u {
            atomicAdd(&histogram[index], n);
        }
    }
}
