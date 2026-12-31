<p align="center"><img src="docs/icon.png" alt="Perspective Crop" width="88"></p>
<h1 align="center">Perspective Crop</h1>
<p align="center"><b>Lightweight native Rust desktop app for straightening ID cards and documents via 4-corner perspective correction.</b></p>
<p align="center"><a href="https://github.com/MhDTam/Perspective-Crop/releases/latest"><b>Download Windows x64 (.exe)</b></a></p>

<p align="center"><img src="docs/screenshot.png" alt="Perspective Crop desktop workspace" width="900"></p>

## Features

- **Automatic boundary detection:** Automatically finds the four corners of a card or document and places draggable handles for quick fine-tuning.
- **Manual corner placement:** Use **Set corners** to click top-left, top-right, bottom-right, and bottom-left corners directly on tricky photos.
- **Instant paste & drag-and-drop:** Open PNG, JPEG, WebP, BMP, or TIFF files, drop files onto the window, or press **Ctrl+V** to paste screenshots and copied files from File Explorer.
- **Standard ID aspect presets:** Choose **Auto**, **ID landscape**, or **ID portrait** for standard card proportions, then export crisp PNG or JPEG (**Ctrl+S**).
- **Fast & private:** Built natively in Rust (`eframe` / `egui`) with zero cloud uploads — all images are processed directly on your PC.

## Keyboard Shortcuts

| Action | Shortcut |
| --- | --- |
| Open photo | `Ctrl+O` |
| Paste photo from clipboard | `Ctrl+V` |
| Save corrected crop | `Ctrl+S` |

## Build from Source

Requires Rust 1.95 or newer:

```sh
cargo run --release --locked
```

---

Developed by **Mohammed Abdulsalam** · [Sonica Studio](https://github.com/MhDTam)
