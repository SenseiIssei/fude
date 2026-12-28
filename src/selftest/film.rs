//! Self test checks for films, the timeline's tools, motion, sound and frames from files.
//! `--part 13` runs only these.

use std::path::Path;

use crate::anim::Cmd;
use crate::app::{Action, App, Dialog};
use crate::frames::{Choice, Kind};
use crate::mf::FilmReader;
use crate::timeline::Act;

/// Size, pictures a second, and every picture of a film.
type Film = ([u32; 2], f64, Vec<Vec<u8>>);

pub(super) fn read_film(p: &Path) -> Result<Film, String> {
    let mut f = FilmReader::open(p)?;
    let mut all = Vec::new();
    while let Some((_, px)) = f.next()? {
        all.push(px);
    }
    Ok((f.size, f.fps, all))
}

/// Mean difference of two pictures, `b` straight colours shown on `back`.
pub(super) fn apart(a: &[u8], b: &[u8], back: [u8; 3]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 255.0;
    }
    let mut sum = 0u64;
    for (p, q) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        for k in 0..3 {
            let want = (q[k] as u32 * q[3] as u32 + back[k] as u32 * (255 - q[3] as u32)) / 255;
            sum += (p[k] as u32).abs_diff(want) as u64;
        }
    }
    sum as f32 / (a.len() / 4 * 3) as f32
}

impl App {
    pub(super) fn films(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.film_export(dir, r, check);
        self.stop_playing();
        self.timeline.open = false;
        self.new_document(2400, 1500, Some([0.97, 0.95, 0.9]));
        self.test_frame();
        self.fit_view();
    }

    /// A layer over see-through paper with `n` drawings, one square each.
    pub(super) fn film_doc(&mut self, n: u32) {
        self.new_document(256, 192, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.canvas.layers[0].visible = false;
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.mark(0);
        for k in 1..n {
            self.cmd(Cmd::New);
            self.mark(k);
        }
    }

    pub(super) fn film_as(&mut self, path: &Path, f: impl FnOnce(&mut Choice)) -> String {
        let mut c = Choice::new(Kind::Mp4, 100, None);
        f(&mut c);
        self.start_export_as(path.to_path_buf(), c);
        self.wait_export()
    }

    fn film_export(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.film_doc(5);
        self.time(Act::Goto(2));
        self.cmd(Cmd::SetHold(3));
        self.cmd(Cmd::Fps(10));
        let want = self.frames_seen();
        self.time(Act::Goto(1));
        let path = dir.join("walk.mp4");
        let back = [40, 90, 200];
        let said = self.film_as(&path, |c| c.back = back);
        if said.contains("Media Feature Pack") {
            check(r, !path.exists(), &format!("film: Windows without the codecs says what is missing ({said})"));
            return;
        }
        let film = read_film(&path);
        let (size, fps, all) = film.clone().unwrap_or_default();
        let off: Vec<f32> = all.iter().zip(&want).map(|(a, b)| apart(a, b, back)).collect();
        let worst = off.iter().copied().fold(0.0, f32::max);
        // A picture against its neighbour: proof that the comparison can see a wrong one.
        let wrong = all.first().zip(want.get(1)).map_or(0.0, |(a, b)| apart(a, b, back));
        let stays = self.canvas.anim.as_ref().map(|a| a.frame) == Some(1) && matches!(self.dialog, Dialog::None);
        check(
            r,
            said.starts_with("Exported") && size == [256, 192] && (fps - 10.0).abs() < 0.01 && all.len() == want.len() && want.len() == 7 && worst < 1.5 && wrong > worst * 3.0 && stays,
            &format!("film: the MP4 read back has every frame at its place ({} of {}, {fps} a second, off by at most {worst:.2}, a wrong frame {wrong:.2}, {said}, {:?})", all.len(), want.len(), film.err()),
        );

        // Another rate, size and quality.
        let fine = std::fs::metadata(&path).map_or(0, |m| m.len());
        let rough = dir.join("walk-rough.mp4");
        let said = self.film_as(&rough, |c| (c.fps, c.pct, c.quality) = (25, 200, 5));
        let film = read_film(&rough).unwrap_or_default();
        let small = std::fs::metadata(&rough).map_or(0, |m| m.len());
        let said2 = self.film_as(&rough, |c| (c.fps, c.pct, c.quality) = (25, 200, 95));
        let big = std::fs::metadata(&rough).map_or(0, |m| m.len());
        // 7 frames at 10 a second are 0.7 seconds: 17.5 pictures at 25.
        check(
            r,
            said.starts_with("Exported") && said2.starts_with("Exported") && film.0 == [512, 384] && (film.1 - 25.0).abs() < 0.01 && (17..=18).contains(&film.2.len()) && small < big,
            &format!("film: rate, size and quality are the ones asked for ({:?}, {} a second, {} pictures, {small} and {big} bytes, {fine} at 100 %)", film.0, film.1, film.2.len()),
        );

        // Esc in the middle, and a file that cannot be written.
        self.start_export(dir.join("not.mp4"), Kind::Mp4, 100, None);
        self.test_frame();
        self.dialog = Dialog::None;
        let said = self.wait_export();
        let left = std::fs::read_dir(dir).map_or(9, |d| d.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("not.")).count());
        let nowhere = self.film_as(&dir.join("no such folder").join("a.mp4"), |_| {});
        self.test_frame();
        check(r, said == "Export cancelled" && left == 0 && nowhere.starts_with("Export failed") && !self.exporting(), &format!("film: cancelling leaves nothing, a bad place gives a message ({said}, {left}, {nowhere})"));

        // The window with its settings.
        self.export_dialog();
        for _ in 0..15 {
            self.test_frame();
        }
        let _ = self.shot(&dir.join("film-dialog.png"));
        self.dialog = Dialog::None;
        self.test_frame();

        // The time lapse as a film ends with the finished picture.
        self.new_document(256, 192, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.act(Action::LapseRecord);
        for k in 0..12 {
            self.mark(k);
        }
        let mut done = self.canvas.read_composite(&mut self.gpu);
        crate::io::unpremultiply(&mut done);
        let path = dir.join("lapse.mp4");
        self.start_export(path.clone(), Kind::Mp4, 100, Some(2));
        let said = self.wait_export();
        let film = read_film(&path).unwrap_or_default();
        let (first, last) = (film.2.first().map_or(255.0, |p| apart(p, &done, [255; 3])), film.2.last().map_or(255.0, |p| apart(p, &done, [255; 3])));
        // Two seconds at 30, the last picture two seconds longer.
        check(
            r,
            said.starts_with("Exported") && film.0 == [256, 192] && film.2.len() == 119 && last < 1.5 && first > last * 3.0,
            &format!("film: the time lapse as MP4 ends with the finished picture ({} pictures, first off by {first:.2}, last {last:.2}, {said})", film.2.len()),
        );
        self.act(Action::LapseDelete);
    }
}
