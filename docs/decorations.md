# Window decorations

Halley draws one compositor-owned primary border around each managed top-level
window. The border and client content share a concentric rounded shape:

```rune
decorations:
  border:
    size 3
    radius 8
    colour-focused "#f4f5f7"
    colour-unfocused "#474d59"
  end

  resize-using-border true
  resize-assist:
    enabled true
    outside-px 6
    corner-px 18
    velocity-px 10
    dwell-ms 1000
  end

  titlebars:
    enabled true
    button-position "right"
    title-position "center"
    show-buttons true
    show-icons false
    show-title true
    # text-size 11
    radius 8
    height 32

    colour-focused "#d65d26"
    colour-unfocused "#474d59"
    foreground-colour-focused "#101418"
    foreground-colour-unfocused "#f4f5f7"
    button-hover-colour "#ffffff"
    button-pressed-colour "#101418"
  end
end
```

`size` and `radius` are logical pixels, multiplied by the display scale, and follow camera zoom. `radius` describes
the client-content corner; the outer border radius is increased by `size`.
Setting `radius` to `0` restores square corners. Setting `size` to `0` hides the
border while retaining rounded client content.

`resize-using-border` lets a managed window be resized by left-dragging its
outer edge or corner. The visible border owns its rendered width, with a
three-pixel strip when no border is drawn. Set it to `false` to keep only the
compositor's modifier-based resize gesture.

`resize-assist` adds forgiveness without widening the strip into app content:

- `outside-px` (0–24) adds a grab area just outside the frame. A visible edge
  can take a plain left drag over a window directly underneath that edge.
  Foreground surfaces, nearby windows that don't cover the edge, titlebar
  buttons, popups, layers, and shell controls keep their clicks.
  The plain left `pan-field` binding still pans on empty Field, but a resize
  target wins when both apply. Other pointer bindings keep their priority.
- `corner-px` (0–48) extends the diagonal targets along the perimeter. It does
  not change the thickness of the strip. Zero keeps the original corner reach.
- `velocity-px` (0–24) caps the extra padding earned by recent pointer motion
  toward an edge. Fast approaches can catch the frame from either direction,
  including a small overshoot. Moving parallel to or away from an edge does not
  earn a boost unless the motion crossed the actual side of the frame, not
  its extension beyond a corner. Zero turns the boost off.
- `dwell-ms` (0–5000, default 1000) grants extra outside padding when the
  pointer pauses near a frame. The bonus matches `outside-px` up to 12 pixels,
  does not stack with the speed boost, and resets when the pointer moves away.
  Zero disables the dwell bonus. It never starts a resize without a press.
- `enabled false` restores the original hit area without disabling border resize.

These widths are measured in logical screen pixels and do not shrink with
Field zoom. Resize assist is for mouse and touchpad pointer input and does not
extend the grab area of fullscreen, maximized, tiled, or pinned windows. Existing
pointer grabs and constraints retain priority. Changes apply on reload;
`halleyctl config resize-assist` reports the live values on compositors that
advertise the `resize-assist-v1` IPC capability (`resize-assist-v2` also reports `dwell_ms`).

An enabled titlebar supplies the top edge of a server-decorated window. The
border then paints only its left, right, and bottom edges. `titlebars.radius`
rounds only the titlebar's top corners; `border.radius` continues to round only
the client body's bottom corners. The requested titlebar `height` is clamped to
1-96 pixels and is raised internally when enabled buttons, the application
icon, or title text need more room. `titlebars.text-size` is clamped to 1-96
pixels and overrides the global `font.size` only for window titles; when omitted,
titles continue to inherit the global size.

The titlebar's outer top edge and corners participate in border resizing.
On resizable floating windows, up to eight screen pixels take priority
over an overlapping titlebar button, leaving the button interior clickable.
When border resizing is disabled or unavailable, buttons retain their full
hitboxes. The rest of the titlebar keeps its existing move and double-click
behavior.

Title text is ellipsized at 240 pixels, scaled with the window, or sooner when
buttons and the application icon leave less room. A centered title group stays
at the titlebar's true geometric center; controls and the pin badge reduce its
width symmetrically rather than displacing it.

Buttons are ordered close/maximize/minimize on the left and
minimize/maximize/close on the right. Hover and pressed colors tint both the
button glyph and a translucent backplate. A field-maximized window uses the
unmaximize glyph so the button reflects the action it will perform.

`title-position` accepts `"left"`, `"center"`, or `"right"`. The application
icon, when enabled, sits immediately before the title and follows it as one
aligned group. Left- and right-aligned groups use the space not occupied by
window buttons. Centered groups are fixed at the true titlebar center and are
ellipsized as needed so they cannot overlap controls or the pin badge.

Field-maximized windows retain their rounded border. Entering true fullscreen
removes compositor chrome immediately, while the client content and geometry
continue animating. The fullscreen surface is square and eligible for direct
scanout from its first presented frame. Mod+F keeps native clients
protocol-windowed so a later F11 or HTML fullscreen request can trigger a fresh
client reflow. Halley retains the tiled-edge hints in this mode to keep
client-drawn corners square; client-owned fullscreen uses the fullscreen state
instead.

Leaving fullscreen keeps compositor chrome hidden during the early return
motion, then gradually fades it into place from 65% to 90% of the existing
animation timeline. Chrome is fully visible before the final settling tail,
and the fade scales with the configured motion duration. The titlebar, body
borders, shadow, and pin badge remain attached to the animated client rectangle
and share one fade. Their pointer hitboxes follow the same geometry. Fully
invisible chrome has no pointer hitboxes.
Snapshot-based fullscreen and maximize transitions blend both client images
inside the same animated rectangle and rounded edge. The blend starts when the
new buffer is accepted; reduced-size images use extra texture samples to reduce
shimmering. [XWayland games](xwayland.md#fullscreen-and-game-mode-changes) use live
frames during the same geometry animation.
After the client commits its windowed state, eligible Field pans can run during
the remaining return animation. Panning moves its windowed destination and
keeps the usual easing and momentum, without cancelling the animation or
resetting the camera when it finishes.
Disabling fullscreen animations restores chrome immediately. Client-drawn
titlebars remain part of the application's own content.

Window screenshots, window screencasts, and Alt+Tab previews include the server titlebar and border. Popups, override-redirect X11
surfaces, and layer-shell surfaces are not decorated.

## Future custom button SVGs

Halley's built-in button artwork and future user-provided artwork are alpha
masks. Source RGB colors are ignored; Halley applies normal, hover, pressed,
and disabled colors. Author each button on a square canvas with a finite square
`viewBox`, a transparent background, one monochrome silhouette, and comfortable
padding around every edge. Convert text and strokes to paths and export as
plain SVG when practical.

Button files must not contain scripts, animation, external references,
embedded bitmap images, fonts, filters, gradients, or masks. Inkscape metadata
is harmless and may remain. Custom file-path settings are not exposed yet;
when they are added, invalid assets will fall back to the matching bundled
button and emit a precise warning.
