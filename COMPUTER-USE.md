# Agenthera Computer Use

Computer Use lets Agenthera inspect and interact with the desktop through a dedicated native tool. It is disabled by default and is independent of workspace file access and command approval.

## Permission and privacy

Enable **Agenthera desktop control** under Settings → Agent. Starting a control session always requests explicit approval. Approval is not inherited from workspace trust or automatic file tool approval.

The model receives desktop screenshots through the configured inference endpoint. This can expose anything visible on the desktop, including private messages, account details and notifications. Enable vision only with an inference endpoint you trust. Desktop screenshots are attached transiently for the next model request and are not persisted in conversation history or debug exports. Typed text is not added to the chat transcript by the computer tool.

## Emergency stop

Press **Esc** at any time while control is active, even when another application has focus. Esc revokes desktop control, cancels the current agent turn and releases keys or mouse buttons held by Agenthera. The in-app Stop control does the same. After Esc, the current task must be started again by the user.

## Platform support and limitations

- **Windows:** native desktop capture and input through Win32. The global Esc listener observes the system keyboard state while a session is active.
- **Linux X11:** desktop capture and input through X11 and XTEST. The libX11 and libXtst runtime libraries are required.
- **Wayland:** not supported. Wayland intentionally restricts global input monitoring and arbitrary desktop capture; Agenthera refuses to start Computer Use in a Wayland session.
- Linux text entry currently supports ASCII only. Windows supports Unicode text input.
- Capture covers the full virtual desktop. Per-monitor selection is not currently exposed; coordinates are relative to the captured desktop.
- Secure desktops, elevated windows, protected content and applications that block synthetic input may not be accessible.

Computer actions are serialized. The agent must capture the screen and observe the result of an action before continuing with the next desktop interaction.