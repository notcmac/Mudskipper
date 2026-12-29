// M4 input camera (L26): where a slide pixel at `uv` samples once the view has turned by the newest input.
// `input_rot` is the uv offset worked out on the CPU (inputcam.rs `uv_offset`: a small-angle turn, exact at the
// screen centre); used only with flag 16 (INPUT_CAM). Past the picture's edge the clamp sampler stretches the edge.
float2 mv_input_rotate(float2 uv) {
    if ((flags & 16u) != 0u) {
        return uv + input_rot;
    }
    return uv;
}
