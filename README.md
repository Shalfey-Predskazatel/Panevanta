![RTX Screen Enhancer and RTX Video Player](assets/social-preview.jpg)

# RTX Screen Enhancer & RTX Video Player

**English** · [Русский](README.ru.md) · [What's new in 0.10.0](docs/RELEASE-NOTES-0.10.0.md) · [Support on Boosty](https://boosty.to/shalfey_predskazatel)

Choose **RTX Screen Enhancer** to enhance a window or monitor, or to export photos and videos. Choose **RTX Video Player** to open a movie, pick a soundtrack and watch the original or switch on RTX effects during playback.

Both apps run independently on Windows 10 and 11 x64. The repository keeps its **Panevanta** address so existing bookmarks and issue links still work.

## Download for Windows x64

[Published releases](https://github.com/Shalfey-Predskazatel/Panevanta/releases) · [0.10.0 source](Source/Rust/)

Version 0.10.0 source is available here. The installers and portable ZIPs will appear in Releases once uploaded.

## RTX Screen Enhancer

![Window capture, RTX effects, session status and export controls](assets/screen.webp)

Select a display or application window and press **Shift + Alt + S** to start or stop processing. The source app keeps playing the audio. Streamer mode provides a separate processed output for OBS. Use the tray controls or compact panel to adjust effects while watching.

- Combine Video Super Resolution, frame generation, RTX HDR and optional Neural Rendering on supported hardware.
- Export individual photos or a video queue. Apply a template to the batch or adjust each file separately. Choose a resolution, codec and container. Pause a video export and resume its saved queue.
- Check the estimated time as settings change. The estimate adapts to measured speed. Source motion, thermals and other GPU work can change the result.
- Use the standard violet theme or monochrome glass, each with light and dark modes.

## RTX Video Player

![Player with playback controls and a separate video processing panel](assets/player.webp)

Open a file with **Ctrl + O**, drag it into the window or use **Ctrl + L** for a supported link. Playback runs inside the app via the included libmpv. A separate mpv installation is unnecessary.

- Select available audio and subtitle tracks, change playback speed and adjust volume. Use the keyboard button for the shortcut list.
- Fit the picture, crop to fill or set zoom. Switch between original playback and RTX processing, inspect statistics or pre-process a local video for buffered viewing.
- Online quality options, tracks and episode lists depend on what the source provides. Some links, protected streams and sign-in-only videos may be unavailable.

## Installation

| RTX Screen Enhancer | RTX Video Player |
|---|---|
| ![Dark installer](assets/setup-screen.webp) | ![Light installer](assets/setup-player-light.webp) |

Choose **Setup** for a per-user installation with Start menu integration and an optional desktop shortcut. Choose **Portable** to extract a full folder and run its named EXE directly. Keep the dependencies next to the executable. Unpack to a writable local folder before opening the application.

The packages include the application runtimes, a WebView2 fallback, FFmpeg and the relevant player components. RTX effects require a compatible NVIDIA GPU and driver. HDR display output needs an HDR-capable monitor with HDR enabled in Windows. Feature availability varies by GPU and driver.

[More screenshots](docs/gallery.md) · [How it works](docs/how-it-works.md) · [Build instructions](docs/building.md) · [Source](Source/Rust/) · [Third-party notices](Source/Rust/THIRD-PARTY.md)

**Shalfey-Predskazatel** · [Boosty](https://boosty.to/shalfey_predskazatel)

Original project code and build scripts are provided under the [MIT license](LICENSE). Branding, artwork, third-party binaries and models retain their respective rights. This independent project is unaffiliated with NVIDIA and Microsoft.
