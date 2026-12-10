# rust-gpx

A cross-platform (Windows & Linux) desktop GPX track viewer and splitter written in Rust with `eframe`/`egui`.

## Why

I often need to split GPS tracks because I forget to switch off the recording when I should. There are quite a few GPX editors out there, but the desktop apps tend to be old and hard to use, and others are web sites that felt clumsy, apart from the privacy aspects of potentially uploading your GPS tracks to someone's server. 

That's when I realized that this is almost 2027 and that I could make one before breakfast and be done with it, so that is literally what I did. I don't know any Rust, and I haven't reviewed the code yet. But it walks like a GPX splitter and quacks like one. YMMV. 

## Screenshots

![Main application window](docs/images/screenshot-gpx-dark.jpg)

## Features

- **Interactive Map Viewer**: Pan, cursor-centered zoom, fit-to-track, metric scale bar, and selectable basemaps (`OpenStreetMap`, `OpenTopoMap`, `Carto Positron`, `Carto Dark`, and `Offline Grid` fallback).
- **Elevation Profile & Inspector**: Interactive elevation vs. distance chart linked with the map, plus track statistics (distance, elevation gain/loss, min/max elevation, duration, segments, point count).
- **Node Selection**: Select any trackpoint by clicking on the map, clicking/dragging on the elevation chart, using the slider, or pressing `Left` / `Right` arrow keys (`Shift` + arrow jumps 10 nodes).
- **Non-Destructive Track Splitting**:
  - Splits the selected `<trk>` at the chosen node into Part 1 (blue) and Part 2 (orange).
  - Duplicates all other original GPX data (`<metadata>`, `<wpt>` waypoints, `<rte>` routes, other `<trk>` tracks, top-level & trackpoint `<extensions>`, attributes, and XML namespaces) into both output files.
  - Saves Part 1 and Part 2 separately via native file dialogs while refusing to overwrite the original file.

## Release Builds

Only the Linux Appimage files have been tested so far, but feel free to try the other builds. I may test the Windows exe later. 

## Building

Requires Rust (`cargo` / `rustc` 1.92+ recommended).

### Linux

No GTK or OpenSSL C development packages are required (uses pure-Rust `rustls` + `ring`, `eframe`, and `rfd` XDG Desktop Portal).

```bash
cargo run --release
# Or open a file directly:
cargo run --release -- examples/sample_alpine_loop.gpx
```

### Windows

Build natively on Windows with the standard Rust MSVC (or GNU) toolchain:

```powershell
cargo build --release
.\target\release\rust-gpx.exe
```

## Running Tests

```bash
cargo test
```

## License

Copyright (C) 2026 Mathews Sunny

This project is licensed under the GNU Affero General Public License v3.0 only (`AGPL-3.0-only`) — see the [LICENSE](LICENSE) file for details.

