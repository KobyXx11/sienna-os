//! sienna-apps: every built-in Sienna app in one program.
//! `sienna-apps files ~/Documents`, `sienna-apps terminal`, `sienna-apps open FILE`…

mod activity;
mod calculator;
mod calendar;
mod clock;
mod editor;
mod files;
mod music;
mod notes;
mod paint;
mod photos;
mod remove;
mod settings;
mod store;
mod swap;
mod sys;
mod terminal;
mod update;
mod video;
mod winapps;
mod wireless;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or(&[]).to_vec();
    let r = match args.first().map(|s| s.as_str()).unwrap_or("files") {
        "files" => files::run(rest),
        "terminal" => terminal::run(rest),
        "editor" => editor::run(rest),
        "notes" => notes::run(),
        "calculator" => calculator::run(),
        "calendar" => calendar::run(),
        "clock" => clock::run(),
        "photos" => photos::run(rest),
        "music" => music::run(rest),
        "video" => video::run(rest),
        "paint" => paint::run(rest),
        "settings" => settings::run(rest),
        "store" => store::run(rest),
        "swap" => swap::run(rest),
        "get" => store::command("install", rest),
        "drop" => store::command("remove", rest),
        "delete" => remove::run(rest),
        "update" => update::run(rest),
        "activity" => activity::run(),
        "winapps" => winapps::run(rest),
        "ctl" => ctl(rest),
        "open" => {
            for f in &rest {
                if let Err(e) = sienna_kit::apps::open(f) {
                    sys::notify("Can't open that", &e, "sienna-files");
                    eprintln!("{e}");
                }
            }
            Ok(())
        }
        "make-icons" => {
            // PNG files of the Sienna icon, for the Windows launcher.
            let d = rest.first().cloned().unwrap_or_else(|| ".".into());
            for s in [256u32, 64, 48, 32, 24, 16] {
                sienna_kit::icons::icon("sienna-logo", s).save_png(std::path::Path::new(&format!("{d}/icon-{s}.png"))).expect("write icon");
            }
            Ok(())
        }
        "make-splash" => make_splash(rest.first().map_or("splash.bmp", |s| s.as_str())),
        a => {
            eprintln!("sienna-apps: there's no app called \"{a}\"");
            std::process::exit(2);
        }
    };
    if let Err(e) = r {
        eprintln!("sienna-apps: {e}");
        std::process::exit(1);
    }
}

/// Sends commands to the desktop's test socket, when it has one, and prints
/// the answers: `sienna-apps ctl windows "launch sienna-files" "shot /tmp/a.png"`.
fn ctl(cmds: Vec<String>) -> Res {
    use std::io::{BufRead, Write};
    let p = std::env::var("SIENNA_CONTROL").unwrap_or_else(|_| format!("{}/sienna-control", std::env::var("XDG_RUNTIME_DIR").unwrap_or_default()));
    let mut s = std::os::unix::net::UnixStream::connect(p)?;
    let mut r = std::io::BufReader::new(s.try_clone()?);
    for c in cmds {
        writeln!(s, "{c}")?;
        let mut l = String::new();
        r.read_line(&mut l)?;
        println!("{}", l.trim_end());
    }
    Ok(())
}

pub type Res = Result<(), Box<dyn std::error::Error>>;

/// The logo shown while the computer starts. Used when building the disk image.
fn make_splash(to: &str) -> Res {
    use sienna_kit::{Canvas, Color, Image, Rect};
    let mut i = Image::new(360, 360);
    let mut cv = Canvas::on_image(&mut i, 1.0);
    cv.clear(Color::BLACK);
    cv.symbol("logo", Rect::new(115.0, 115.0, 130.0, 130.0), Color::white(0.94), 1.0);
    let mut out = image::RgbImage::new(360, 360);
    for (p, q) in i.px.iter().zip(out.pixels_mut()) {
        let [b, g, r, _] = p.to_le_bytes();
        q.0 = [r, g, b];
    }
    out.save_with_format(to, image::ImageFormat::Bmp)?;
    Ok(())
}
