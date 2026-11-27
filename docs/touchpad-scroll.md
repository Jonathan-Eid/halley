# Touchpad scroll sensitivity

Set `input.touchpad.scroll-factor` to a number from `0.1` to `5.0` (inclusive). The default is `1.0`; smaller values slow client scrolling and larger values speed it up. For example:

```rune
input:
  touchpad:
    scroll-factor 0.5
  end
end
```

The setting is applied on config reload. It scales horizontal and vertical finger-source scroll deltas sent to clients, including lock-screen clients. It does not change physical wheel scrolling, libinput natural scrolling, or compositor gestures and scrolling. This is a global finger-source setting, not a per-device override; other devices reporting finger-source axes are also affected.
