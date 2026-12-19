# Agenthera Computer Use

Computer Use lets Agenthera inspect and interact with the desktop through a dedicated native tool. It is disabled by default and is independent of workspace file access and command approval.

## Permission and privacy

Enable **Agenthera desktop control** under Settings → Agent. Starting a control session always requests explicit approval. Approval is not inherited from workspace trust or automatic file tool approval.

The model receives desktop screenshots through the configured inference endpoint. This can expose anything visible on the desktop, including private messages, account details and notifications. Enable vision only with an inference endpoint you trust. Desktop screenshots are attached transiently for the next model request and are not persisted in conversation history or debug exports. Typed text is not added to the chat transcript by the computer tool.

## Emergency stop

Press **Esc** at any time while control is active, even when another application has focus. Esc revokes desktop control, cancels the current agent turn and releases keys or mouse buttons held by Agenthera. The in-app Stop control does the same. After Esc, the current task must be started again by the user.

## Platform support and limitations

- **Windows:** native desktop capture and input through Win32. The global Esc listener observes the system keyboard state while a session is active.
- **Linux X11:** desktop capture and input through X11 and XTEST. The libX11, libXrandr and libXtst runtime libraries are required.
- **Wayland:** not supported. Wayland intentionally restricts global input monitoring and arbitrary desktop capture; Agenthera refuses to start Computer Use in a Wayland session.
- Linux text entry currently supports ASCII only. Windows supports Unicode text input.
- Computer Use enumerates active displays and captures one monitor at a time. Start with `computer(action="monitors")` to obtain each monitor's zero based index, name, position, native resolution and screenshot resolution. Its attached image is already a usable screenshot of the selected monitor. The primary monitor is used for enumeration and overview by default. Resolve a user request such as “the second monitor” against the returned list (normally index `1`). If the target is another monitor, first request `computer(action="screenshot", monitor=N)` and inspect that image before choosing coordinates. Use `computer(action="overview")` for a downscaled, read only view of the full virtual desktop when you need spatial orientation.
- When multiple displays are active, pass the selected `monitor` index to every action after enumeration, including `screenshot`, pointer actions, `type`, `keypress` and `wait`. Agenthera rejects omitted monitor indices on multi monitor systems instead of silently targeting the primary display. Keep the same index throughout an interaction so every returned screenshot is from the intended display. Use `Alt+Tab` only to change the focused application; it does not select a monitor. Coordinates are pixels in the most recently attached screenshot for that monitor, not global desktop coordinates. Agenthera maps them to native display coordinates, including negative monitor origins and screenshot downscaling. Never use overview image coordinates for interaction. Each desktop action executes first and then returns a fresh screenshot; use that post action image to choose the next coordinates instead of requesting a separate screenshot before every input. For clicks, call `click`, `double_click` or `right_click` directly at the target coordinates because each action moves the pointer and clicks in one call. Use `move` only to reposition without clicking. Call `screenshot` only when you need to refresh the view without acting or the display may have changed outside Agenthera.
- Different monitor resolutions and arrangements are supported. On Windows, per monitor DPI awareness is requested before the application creates its windows.
- Secure desktops, elevated windows, protected content and applications that block synthetic input may not be accessible.

Computer actions are serialized. For each input action, Agenthera performs the input first and captures the selected monitor immediately afterward. The agent should inspect that post action screenshot before choosing the next interaction; it should not take a separate screenshot before each action. If the display layout changes during a session, call `monitors` again to refresh its indices.