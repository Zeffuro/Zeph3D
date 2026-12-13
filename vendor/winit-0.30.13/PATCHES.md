# Local patch

This copy of Winit 0.30.13 backports the upstream Wayland change that keeps text input alive until the seat is removed. [Upstream change](https://github.com/rust-windowing/winit/commit/f0a83481c233c714d061356305f89bace0106f39)

On Windows, `WM_MOUSELEAVE` clears the cached position so the next move reports coordinates even when the pointer returns to the same pixel.
