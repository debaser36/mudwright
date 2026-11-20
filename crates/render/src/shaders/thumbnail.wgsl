// Downscales the centered 16:9 part of the finished 3D image to a save thumbnail (ENG-REN,
// Presentation). Each thumbnail pixel averages, in linear light, the source texels that its
// footprint touches; the footprint's bounds use integer math, so the CPU can repeat it exactly.

@group(0) @binding(0) var source: texture_2d<f32>;

const THUMBNAIL: vec2<u32> = vec2<u32>(320u, 180u);
const MAX_FOOTPRINT: u32 = 32u;

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

@fragment
fn thumbnail(in: Fullscreen) -> @location(0) vec4<f32> {
    let size = textureDimensions(source);
    var crop = size;
    if size.x * 9u > size.y * 16u {
        crop.x = size.y * 16u / 9u;
    } else {
        crop.y = size.x * 9u / 16u;
    }
    let origin = (size - crop) / 2u;
    let pixel = vec2<u32>(in.position.xy);
    let lo = origin + pixel * crop / THUMBNAIL;
    let hi = min(max(origin + ((pixel + 1u) * crop + THUMBNAIL - 1u) / THUMBNAIL, lo + 1u), lo + MAX_FOOTPRINT);
    var sum = vec3<f32>(0.0);
    for (var y = lo.y; y < hi.y; y++) {
        for (var x = lo.x; x < hi.x; x++) {
            sum += to_linear(textureLoad(source, vec2<u32>(x, y), 0).rgb);
        }
    }
    let count = f32((hi.x - lo.x) * (hi.y - lo.y));
    return vec4<f32>(to_srgb(sum / count), 1.0);
}
