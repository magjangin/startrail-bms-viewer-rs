//! 게임 안의 곡 표에서 화면에 나오는 제목·작곡가·난이도를 읽는다. 표도 채보처럼 Lyrebird 방식으로 잠겨 있다.
//!
//! - `resources.assets`의 `SXGT_TextAsset - Data_Track`: 정식 곡 표. 나중에 더해진 곡은 없다.
//! - `sharedassets0.assets`의 `LocalizeText - Item_Tracks`: 곡 아이콘 이름("제목 아이콘 A"). 위 표에 없는 곡의 제목만 얻는다.
//!
//! 두 곳 모두에 없는 곡은 곡 ID를 그대로 보여 준다. 나중에 더해진 곡의 작곡가는 게임 폴더에 없고, 난이도는 채보 이름에서 얻는다.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use crate::jackets::{some_text, AssetFile, JacketRef, ListRow, SongInfo};
use crate::lyrebird;
use crate::models::SongEntry;

type Titles = HashMap<String, SongInfo>;

/// 곡 목록에 보일 제목과 자켓을 채운다.
pub fn apply(songs: &mut [SongEntry], data_dir: &Path, bundles_dir: &Path) {
    let titles = load(data_dir);
    let thumbnails = find_thumbnails(bundles_dir);
    for song in songs {
        let jacket = match (&thumbnails, &song.cover_bundle_path, &song.cover_asset_name) {
            (Some(file), _, _) => Some(JacketRef::new(file, format!("#THUMB_{}", song.id))),
            (None, Some(file), Some(asset)) => Some(JacketRef::new(file, asset)),
            _ => None,
        };
        let mut info = titles
            .get(&song.id.to_lowercase())
            .cloned()
            .unwrap_or_else(|| SongInfo {
                title: song.title.clone(),
                ..Default::default()
            });
        if info.level.is_none() {
            info.level = chart_levels(song.charts.iter().map(|chart| chart.name.as_str()));
        }
        song.row = ListRow::song(&song.id, &song.title, song.charts.len(), Some(info), jacket);
    }
}

/// `SXGTBIN_03`의 번호가 기본 난이도다. 정식 표가 있는 182곡 중 179곡에서 표와 같았다.
/// `starlight`처럼 번호가 없는 특별 채보의 난이도는 알 수 없어 뺀다.
fn chart_levels<'a>(names: impl Iterator<Item = &'a str>) -> Option<String> {
    let levels: BTreeSet<u32> = names
        .filter_map(|name| name.strip_prefix("SXGTBIN_")?.parse().ok())
        .collect();
    some_text(
        &levels
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(" / "),
    )
}

/// 게임이 곡 고르는 화면에 쓰는 정사각 썸네일. 곡 번들의 자켓(16:9, 곡당 수십 MB)을 열지 않아도 된다.
fn find_thumbnails(bundles_dir: &Path) -> Option<PathBuf> {
    fs::read_dir(bundles_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("thumbnail_assets_all_") && name.ends_with(".bundle")
        })
}

fn load(data_dir: &Path) -> Titles {
    let mut titles = Titles::new();
    if let Some(csv) = read_table(
        &data_dir.join("resources.assets"),
        "SXGT_TextAsset - Data_Track",
    ) {
        add_tracks(&csv, &mut titles);
    }
    if let Some(csv) = read_table(
        &data_dir.join("sharedassets0.assets"),
        "LocalizeText - Item_Tracks",
    ) {
        add_item_names(&csv, &mut titles);
    }
    titles
}

fn read_table(path: &Path, name: &str) -> Option<String> {
    match AssetFile::open(path).and_then(|mut file| file.read_text(name)) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes?).into_owned();
            Some(if lyrebird::looks_encrypted(&text) {
                lyrebird::decrypt_unicode(&text)
            } else {
                text
            })
        }
        Err(e) => {
            eprintln!("[startrail] 곡 표 '{name}'를 읽지 못했습니다: {e}"); // 제목 없이 곡 ID로 보여 준다.
            None
        }
    }
}

/// 열: 번호, ID, Level_STD, Level_LITE, DisplayName, DisplayName_EN, Composer, …
fn add_tracks(csv: &str, titles: &mut Titles) {
    for row in parse_csv(csv) {
        if row.len() < 7 || row[0].trim().parse::<i32>().is_err() {
            continue;
        }
        let (Some(id), Some(title)) = (some_text(&row[1]), some_text(&row[4])) else {
            continue;
        };
        let levels: Vec<&str> = row[2]
            .split('/')
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(|x| x.trim_start_matches('0'))
            .collect();
        titles.entry(id.to_lowercase()).or_insert(SongInfo {
            title,
            artist: some_text(&row[6]),
            level: some_text(&levels.join(" / ")),
        });
    }
}

/// 열: `곡ID_icon_0`, 한국어, 일본어, 영어 이름
fn add_item_names(csv: &str, titles: &mut Titles) {
    for row in parse_csv(csv) {
        let Some(id) = row.first().and_then(|s| s.strip_suffix("_icon_0")) else {
            continue;
        };
        if let Some(title) = row.get(1).and_then(|name| some_text(strip_icon(name))) {
            titles.entry(id.to_lowercase()).or_insert(SongInfo {
                title,
                ..Default::default()
            });
        }
    }
}

/// "제목 아이콘", "제목 아이콘 A"에서 제목만 남긴다.
fn strip_icon(name: &str) -> &str {
    let name = name.trim_end();
    let base = name
        .strip_suffix(|c: char| c.is_ascii_uppercase())
        .filter(|rest| rest.ends_with(char::is_whitespace))
        .map_or(name, str::trim_end);
    base.strip_suffix("아이콘").unwrap_or(name)
}

/// 쉼표 표. 큰따옴표로 묶인 칸 안의 쉼표·줄바꿈·`""`를 그대로 살린다.
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            _ if quoted => cell.push(c),
            '"' if cell.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut cell)),
            '\n' => {
                row.push(cell.trim_end_matches('\r').to_string());
                cell.clear();
                rows.push(std::mem::take(&mut row));
            }
            _ => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell.trim_end_matches('\r').to_string());
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_table_gives_title_artist_and_levels() {
        let csv = "No,ID,Level_STD,Level_LITE,DisplayName,DisplayName_EN,Composer,x\r\n\
                   1,TestSong,02/05/09/13,01/02,\"제목, \"\"부제\"\"\",Title,작곡가,\r\n\
                   2,NoTitle,1,1,,,x,\r\n";
        let mut titles = Titles::new();
        add_tracks(csv, &mut titles);
        assert_eq!(titles.len(), 1);
        let song = &titles["testsong"];
        assert_eq!(song.title, "제목, \"부제\"");
        assert_eq!(song.artist.as_deref(), Some("작곡가"));
        assert_eq!(song.level.as_deref(), Some("2 / 5 / 9 / 13"));
    }

    #[test]
    fn item_names_fill_only_missing_songs() {
        let mut titles = Titles::from([(
            "old".to_string(),
            SongInfo {
                title: "정식 제목".into(),
                ..Default::default()
            },
        )]);
        add_item_names("old_icon_0,다른 이름 아이콘 A\nNew_icon_0,새 곡 아이콘 B,,\nPlain_icon_0,새 곡 2 아이콘\nNew_icon_1,x\r\nLast_icon_0,마지막 곡 아이콘\r", &mut titles);
        assert_eq!(titles["old"].title, "정식 제목");
        assert_eq!(titles["new"].title, "새 곡");
        assert_eq!(titles["plain"].title, "새 곡 2");
        assert_eq!(titles["last"].title, "마지막 곡");
        assert_eq!(titles.len(), 4);
        assert_eq!(strip_icon("PLAN B"), "PLAN B");
    }

    #[test]
    fn levels_come_from_numbered_charts() {
        let names = [
            "SXGTBIN_13",
            "SXGTBIN_03",
            "SXGTBIN_03_L",
            "SXGTBIN_09_L",
            "SXGTBIN_starlight",
            "SXGTBIN_10",
        ];
        assert_eq!(
            chart_levels(names.into_iter()).as_deref(),
            Some("3 / 10 / 13")
        );
        assert_eq!(chart_levels(["SXGTBIN_mystic1"].into_iter()), None);
    }

    #[test]
    fn real_songs_have_titles_and_jackets() {
        let root = crate::bundle_scanner::get_default_game_root();
        let root = Path::new(&root);
        if !root.is_dir() {
            return;
        }
        let (songs, _) = crate::bundle_scanner::scan_songs(root).unwrap();
        crate::jackets::check_rows(songs.iter().map(|s| &s.row));
        assert!(songs.iter().filter(|s| s.row.title != s.id).count() > 200);
    }
}
