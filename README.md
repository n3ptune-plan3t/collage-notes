# collage-notes

Paste screenshots and images, get an auto-arranged A4 collage (fills each page, picks sizes,
order and rows for you), then export a PDF. **Native Wayland. No GTK, no Qt, no GPU.**
One ~3 MB binary; the only runtime library is `libxkbcommon`.

```
collage-notes [FILES...]            # open the window (images or .collage projects)
collage-notes a.png b.png --pdf out.pdf   # headless export, no compositor needed
```

Paste with `Ctrl+V`, drop files on the window, or turn on **Capture** and just copy images.
Drag to reorder, `Shift`+drag to float/overlap, drag a corner to resize, double-click to crop.
`Menu` lists every command with its shortcut. Needs any system TTF font (no font is bundled).

Notes: window decorations are server-side (`xdg-decoration`), so GNOME/mutter shows no title bar.
File open/save use an in-window path prompt (no portal dependency). Print uses `lp`.
Projects are the same `.collage` zip format as the old Python version, which lives in `legacy/`.
