# Wallpaper

Halley's compositor wallpaper is disabled by default:

```rune
wallpaper:
  mode "none"
end
```

`none` creates no wallpaper render element. Pixels with no other scene
content are simply cleared to opaque black; Halley does not enforce a
wallpaper colour.

The wallpaper is part of the shared renderer, so TTY, nested Winit,
screenshots and screencopy use the same scene. It is always appended
behind the protocol `background` layer. Windows, panels, overlays, capture UI,
and the cursor therefore remain above it. An active session lock replaces the
desktop with its fail-closed lock scene and never exposes the wallpaper.

## Classic images

```rune
wallpaper:
  mode "classic"
  path "~/Pictures/wallpaper.png"
  fit "cover"
  intensity 1.0
end
```

`fit` accepts:

- `cover`: fill the output and crop the image's longer axis;
- `contain`: show the whole image, centered with black around it;
- `stretch`: resize independently on both axes.

Relative paths resolve from the directory containing `halley.rune`. `~/`
expands through the current home directory. Images are decoded and uploaded
once per renderer context, then reused across frames and outputs.
`intensity` is clamped to the image opacity range for classic wallpapers.

## Field shaders

```rune
wallpaper:
  mode "field-shader"
  shader "space"
  colour "#181a26"
  accent-colour "#8fa8d8"
  intensity 1.0
  animated true
end
```

`shader "space"` uses the exact old-Halley space shader bundled with Halley.
It maps through the current output camera, so panning and zooming stay spatially
coherent. `animated true` restores the old-Halley star-field motion; use
`animated false` to stop time-based motion without disabling camera response.
Halley requests continued frames only while an animated field shader is visible;
a settled, opaque fullscreen window suppresses that work and remains eligible
for automatic VRR.

A shader value other than `space` is treated as a fragment-shader path. Custom
shaders use the same Smithay texture-shader interface as the bundled shader and
may consume:

- `v_coords`, `tex`, and `alpha`;
- `u_resolution`, `u_camera_center`, and `u_camera_size`;
- `u_time` and `u_intensity`;
- `u_base_color` and `u_accent_color`.

The standard shader source must retain Smithay's `//_DEFINES` insertion marker.

To combine fixed artwork with a camera-responsive effect, provide an RGBA PNG
as `path`:

```rune
wallpaper:
  mode "field-shader"
  path "wallpapers/foreground.png"
  shader "wallpapers/sky.frag"
  fit "cover"
  animated false
end
```

`tex` then samples the full artwork as premultiplied RGBA, and `v_coords`
runs from `(0, 0)` at the output's top left to `(1, 1)` at its bottom right.
In field-shader mode Halley does not apply `fit` to the texture; implement
`cover` (or any other mapping) in the shader using output and artwork aspect
ratios. Use these screen coordinates for fixed artwork and use the Field
camera uniforms only for the moving parts. Without `path`, the shader still
gets the original opaque white 1×1 texture.

If specified artwork cannot be decoded or uploaded, or a custom shader cannot
be read or compiled, Halley logs the failure and uses bundled space. If the
fallback cannot be rendered either, the empty background remains black. Assets
are cached by path in each renderer context, including failures: replacing a
file in place is not a hot reload. Select a new path when revising an asset.

The old `background:` and `gesso:` section names remain accepted, but
`wallpaper:` is the current section; see [older spellings](older-spellings.md).
