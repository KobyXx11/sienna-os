//! Draws icons, symbols, widgets and wallpapers to PNG files, to check how they look.
use sienna_kit::*;
use std::path::Path;

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let p = |n: &str| Path::new(&out).join(n);
    // Icons
    let names: Vec<&str> = apps::BUILTIN.iter().map(|b| b.0).chain(["sienna-trash", "sienna-trash-full", "sienna-video", "sienna-chess", "sienna-browser", "sienna-logo", "folder", "folder-download", "folder-photo", "file-text", "file-code", "file-image", "file-exe", "file-pdf", "file-archive", "file-plain"]).collect();
    let (cols, cell) = (8, 124usize);
    let rows = names.len().div_ceil(cols);
    let mut img = wallpaper::render("dunes", cols * cell, rows * cell, false);
    let mut cv = Canvas::on_image(&mut img, 1.0);
    for (i, n) in names.iter().enumerate() {
        let ic = icons::icon(n, 112);
        cv.image(&ic, Rect::new((i % cols * cell + 6) as f32, (i / cols * cell + 6) as f32, 112.0, 112.0), 0.0, 1.0);
    }
    img.save_png(&p("icons.png")).unwrap();
    // Symbols
    let syms = ["search", "chevron-left", "chevron-right", "chevron-down", "updown", "plus", "minus", "xmark", "check", "folder", "folder-plus", "doc", "doc-text", "house", "desktop", "dock", "download", "trash", "wifi", "globe", "speaker", "speaker-low", "speaker-off", "bell", "bluetooth", "moon", "sun", "grid", "list", "columns", "sidebar", "pencil", "compose", "play", "pause", "next", "prev", "stop", "note", "photo", "film", "clock", "calendar", "person", "lock", "power", "restart", "sleep", "cpu", "memory", "drive", "info", "warning", "share", "eye", "star", "terminal", "apps", "window", "windows", "keyboard", "mouse", "contrast", "arrow-left", "arrow-right", "ellipsis", "copy", "undo", "redo", "bag", "box", "pulse", "camera", "expand", "brush", "command", "tools", "gauge", "gamepad", "gear", "logo"];
    let mut img = Image::new(14 * 46, syms.len().div_ceil(14) * 46);
    let mut cv = Canvas::on_image(&mut img, 1.0);
    cv.clear(Color::WHITE);
    for (i, n) in syms.iter().enumerate() {
        cv.symbol(n, Rect::new((i % 14 * 46 + 9) as f32, (i / 14 * 46 + 9) as f32, 28.0, 28.0), Color::black(0.8), 1.0);
    }
    img.save_png(&p("symbols.png")).unwrap();
    // Wallpapers
    let (w, h) = (480usize, 300usize);
    let mut sheet = Image::new(w * 4, h * 4);
    let mut k = 0;
    for dark in [false, true] {
        for pr in wallpaper::PRESETS {
            let i = wallpaper::render(pr.id, w, h, dark);
            let mut cv = Canvas::on_image(&mut sheet, 1.0);
            cv.image(&i, Rect::new((k % 4 * w) as f32, (k / 4 * h) as f32, w as f32, h as f32), 0.0, 1.0);
            k += 1;
        }
    }
    sheet.save_png(&p("walls.png")).unwrap();
    // Widgets, light and dark
    let mut sheet = Image::new(1240, 470);
    for (n, dark) in [false, true].into_iter().enumerate() {
        let th = Theme::new(dark, "Blue");
        let mut im = Image::new(620, 470);
        let mut cv = Canvas::on_image(&mut im, 1.0);
        cv.clear(th.window);
        let (mut inp, mut mem) = (Input { active: true, mouse: (-1.0, -1.0), ..Default::default() }, Memory::default());
        let mut ui = Ui::new(&mut cv, &mut inp, &mut mem, th, (620.0, 470.0));
        let st = ui.style(13.0);
        ui.label(Rect::new(20.0, 12.0, 400.0, 34.0), "The quick brown fox — Größe 日本 😀", &ui.style(22.0).bold(), Align::Left);
        ui.label(Rect::new(20.0, 44.0, 560.0, 20.0), "Body text at 13 points, with secondary text beside it.", &st, Align::Left);
        ui.label(Rect::new(20.0, 64.0, 560.0, 18.0), "Secondary text at 11.5 points for captions and details", &ui.style2(11.5), Align::Left);
        ui.button(Rect::new(20.0, 96.0, 90.0, 26.0), "Cancel");
        ui.primary(Rect::new(120.0, 96.0, 90.0, 26.0), "Save");
        ui.button_look(Rect::new(220.0, 96.0, 90.0, 26.0), "Delete", Look::Danger, true);
        ui.button_look(Rect::new(320.0, 96.0, 90.0, 26.0), "Disabled", Look::Normal, false);
        ui.icon_toggle(Rect::new(424.0, 95.0, 30.0, 28.0), "grid", true, true);
        ui.icon_button(Rect::new(458.0, 95.0, 30.0, 28.0), "list");
        let (mut a, mut b, mut c) = (true, false, true);
        ui.toggle(Rect::new(20.0, 136.0, 40.0, 26.0), "a", &mut a);
        ui.toggle(Rect::new(70.0, 136.0, 40.0, 26.0), "b", &mut b);
        ui.checkbox(Rect::new(130.0, 136.0, 160.0, 26.0), "Show hidden files", &mut c);
        ui.checkbox(Rect::new(290.0, 136.0, 160.0, 26.0), "Unchecked", &mut b);
        let mut v = 0.6;
        ui.slider(Rect::new(20.0, 176.0, 220.0, 24.0), "s", &mut v, 0.0, 1.0);
        let mut sel = 1;
        ui.segmented(Rect::new(260.0, 176.0, 220.0, 26.0), "seg", &["Day", "Week", "Month"], &mut sel);
        ui.popup(Rect::new(20.0, 214.0, 180.0, 26.0), "p", "Medium", &["Small", "Medium"]);
        let (mut t1, mut t2, mut t3) = ("Report final.txt".to_string(), String::new(), "secret".to_string());
        ui.focus("f1");
        ui.field(Rect::new(220.0, 214.0, 180.0, 26.0), "f1", &mut t1, "Name");
        ui.search(Rect::new(420.0, 214.0, 180.0, 28.0), "f2", &mut t2, "Search");
        ui.password(Rect::new(20.0, 256.0, 180.0, 26.0), "f3", &mut t3, "Password");
        ui.progress(Rect::new(220.0, 266.0, 260.0, 6.0), 0.42);
        ui.spinner(Rect::new(500.0, 258.0, 22.0, 22.0));
        ui.group(Rect::new(20.0, 300.0, 580.0, 90.0));
        ui.label(Rect::new(34.0, 300.0, 300.0, 45.0), "Appearance", &st, Align::Left);
        ui.hline(34.0, 345.0, 566.0);
        ui.label(Rect::new(34.0, 345.0, 300.0, 45.0), "Reduce motion", &st, Align::Left);
        ui.label(Rect::new(20.0, 404.0, 580.0, 24.0), "fn main() { println!(\"Hello from Rust\"); }  0123456789", &ui.style(13.0).mono(), Align::Left);
        ui.label(Rect::new(20.0, 430.0, 200.0, 24.0), "A long label that has to be cut short somewhere", &st, Align::Left);
        let mut cv = Canvas::on_image(&mut sheet, 1.0);
        cv.image(&im, Rect::new(n as f32 * 620.0, 0.0, 620.0, 470.0), 0.0, 1.0);
    }
    sheet.save_png(&p("widgets.png")).unwrap();
}
