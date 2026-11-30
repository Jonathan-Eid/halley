# Screen sharing and the desktop portal

Halley's desktop portal is the safe bridge used by OBS, browsers, and chat
applications when they ask to capture the desktop. The application does not
choose a compositor surface directly. Halley opens its own modal chooser and
returns only the source the user confirms. The separately configured Nightfall
exception below does not change the chooser for other apps.

## Choosing a source

When an application supports both source types, the chooser first shows a
bottom bar:

- **Monitor** enters monitor-picking mode.
- **Window** enters window-picking mode.

If the application already requests only monitors or only windows, Halley
enters that picking mode directly and does not place a second source-category
menu over the application's own chooser. Use the pointer or Left/Right and
Enter. Escape returns from a picking mode to the bottom bar only for requests
that support both source types; otherwise it cancels the request.
In a picking mode, the arrow keys cycle through eligible monitors or visible
windows; Enter confirms the highlighted source. Windows blocked from sharing
are omitted from the keyboard choices.

For screenshots, arrow keys choose a monitor or window. In region mode,
arrows move the region by 10 logical pixels and Shift+arrow resizes its
bottom-right edge; Enter captures and Escape returns or cancels.

Monitor and window picking dim everything outside the candidate. This is only
chooser chrome and is never included in the resulting stream.

## Privacy and window sharing indicators

Set `block-screencast true` in a matching window or layer rule to omit that content from portal monitor shares, revealing what is behind it. Window rules default to first-match, with opt-in composition; layer rules use first-match. A protected window cannot be selected for a new window share; enabling its rule during an existing share turns its stream black. Windows and layer surfaces remain visible on the local display. These rules do not apply to screenshots or direct Wayland capture protocols. See [window and layer rules](window-rules.md) for matching syntax.

A directly shared window has a red outline on the local display until its last share ends. The outline is not included in portal streams and does not mark windows merely visible in a shared monitor. Configure its size and colour with:

```rune
decorations:
  screencast-indicator:
    size 4
    colour "#f0333d"
  end
end
```

While privacy rules are active, cached overview and focus-cycle scenes are black in monitor shares, and cached previews and backdrop blur are suppressed. XWayland override-redirect surfaces are also blocked while any window privacy rule is active because they cannot always be reliably associated with their owner.

## OBS

Add a **Screen Capture (PipeWire)** source in OBS. Halley's Monitor/Window bar
should appear, followed by the appropriate click-to-pick mode. Once confirmed,
OBS receives a live PipeWire stream. Closing the OBS source closes the portal
session and removes its PipeWire node.

The portal supports hidden, embedded, and metadata cursor modes. The requesting
application chooses the mode; no Halley configuration key is required.

Halley offers every DMA-BUF modifier that both its renderer can import and its
GBM device can allocate, with the renderer-preferred tiled modifier first, and
acknowledges each such capture only after the renderer fence signals. PipeWire
therefore queues a frame only when its GPU work is complete. The same stream
also offers a producer-owned shared-memory format as a last-resort fallback;
clients can choose a compatible linear DMA-BUF without changing the preferred
zero-copy path used by consumers such as OBS.
The portal queries the compositor's render device and supported modifiers
before allocating, so nested/software sessions use shared memory safely and
multi-GPU systems never guess a render node.

PipeWire frames use the standard variable-framerate/max-framerate fields and
carry header and full-damage metadata. DMA-BUF chunks remain explicitly
nonempty even though their modifier-dependent allocation size is not expressed
as `stride * height`; this matches the established wlr/Hyprland portal
contract used by OBS.

Capture is consumer-driven. A compositor frame is produced only when PipeWire
requests a buffer, at the negotiated rate up to 60 frames per second. There is
no continuously refreshed full-output CPU cache or per-frame compositor
connection.

## Nightfall monitoring (opt-in)

To approve unattended Nightfall monitor sharing, set these variables in the
**Halley portal backend** service environment, not in the calling client:

- `HALLEY_NIGHTFALL_CAPTURE_EXE`: absolute path to the trusted, native Nightfall
  capture executable that opens the session bus connection. Do not allowlist an
  interpreter, generic launcher, or executable writable by untrusted software.
- `HALLEY_NIGHTFALL_CAPTURE_OUTPUTS`: comma-separated, case-sensitive physical
  connector names, for example `DP-2,HDMI-A-1`. This is an allowlist, not a
  priority order by default. Nightfall requests an exact connector.
- Optional `HALLEY_NIGHTFALL_CAPTURE_FALLBACK=active-physical`: explicitly permit
  the trusted executable to capture one currently active physical monitor even
  if its connector is not listed. Halley honors a live requested monitor first,
  then tries live connectors from the list in configured order, then any other
  live physical connector in name order. Virtual, disabled, and locked outputs
  are not fallback targets. Other applications still need ordinary consent.

Both required variables must be set. The feature requires Linux session-bus process-FD
credentials (`GetConnectionCredentials` with `ProcessFD`) and local access to
the native caller's `/proc/PID/exe`. Halley checks the sender's executable path
and pinned file identity. Configure this only on a trusted local desktop;
executable matching is not a sandbox or a defense against untrusted code that
can control Nightfall or its D-Bus connection. Backend startup reads the
settings; replacing the trusted executable invalidates authorization until the
backend loads the replacement. Update the portal and compositor together.

Client sequence, on **one D-Bus connection**:

1. Call public `org.freedesktop.portal.ScreenCast.CreateSession` and wait for
   the successful `Request.Response` with `session_handle` (returned as a
   string; pass it as an object path below).
2. Call `AuthorizeNightfallMonitor(o session_handle, s connector) → ()` on
   `org.freedesktop.impl.portal.ScreenCast`, destination
   `org.freedesktop.impl.portal.desktop.halley`, object
   `/org/freedesktop/portal/desktop`. A denied or disabled authorization returns
   `org.freedesktop.DBus.Error.AccessDenied`; do not proceed automatically.
3. Within 30 seconds, use public `SelectSources` (`types=1`, `multiple=false`)
   and wait for its successful response. It consumes authorization once. No
   window, mixed, or multi-source request can use this exception. By default an
   unavailable output fails selection; the opt-in above enables fallback. A
   locked session or no usable physical output still fails selection.
4. Use the normal public `Start` and `OpenPipeWireRemote` methods. The ordinary
   screen sharing privacy rules still apply.

To change monitors, close the old session and repeat with the new connector.

## Session routing

`XDG_CURRENT_DESKTOP` must include `Halley`, and the installed
`halley-portals.conf` routes the ScreenCast and Screenshot interfaces to
`xdg-desktop-portal-halley`. Distribution packages install the matching D-Bus
and systemd user-service files from `packaging/`.

The compositor and portal use a versioned local capture protocol. The packaged
Halley backend service follows the desktop portal frontend's stop and restart
operations. Halley refreshes that frontend after publishing a new TTY session's
display environment, so the backend also starts fresh instead of retaining an
older executable or session state across logins.

After installing updated user-service files, run `systemctl --user daemon-reload`.
For an existing session, `systemctl --user restart xdg-desktop-portal.service`
refreshes both services. Custom backend units should include
`PartOf=graphical-session.target xdg-desktop-portal.service` too. Without that
relationship, restart `xdg-desktop-portal-halley.service` explicitly after
updating its binary.
