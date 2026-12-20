//! Release names and dates of the DLC packs (`update\x64\dlcpacks\<pack>`), for the object
//! browser's DLC filter and the MCP: `(2024/12) Agents of Sabotage`. Packs not listed here show
//! their pack name only.

/// `(pack, release month as yyyy/mm, title)`, oldest first.
const PACKS: &[(&str, &str, &str)] = &[
    ("mpbeach", "2013/11", "Beach Bum"),
    (
        "mpvalentines",
        "2014/02",
        "Valentine's Day Massacre Special",
    ),
    ("mpbusiness", "2014/03", "The Business Update"),
    ("mpbusiness2", "2014/05", "The High Life Update"),
    ("mphipster", "2014/06", "I'm Not a Hipster"),
    ("mpindependence", "2014/07", "Independence Day Special"),
    ("mppilot", "2014/08", "San Andreas Flight School"),
    ("mplts", "2014/10", "Last Team Standing"),
    ("spupgrade", "2014/11", "Story mode upgrade"),
    ("mpchristmas2", "2014/12", "Festive Surprise 2014"),
    ("mpheist", "2015/03", "Heists"),
    ("mpluxe", "2015/06", "Ill-Gotten Gains Part 1"),
    ("mpluxe2", "2015/07", "Ill-Gotten Gains Part 2"),
    ("mpreplay", "2015/09", "Rockstar Editor"),
    ("mplowrider", "2015/10", "Lowriders"),
    ("mphalloween", "2015/10", "Halloween Surprise"),
    ("mpapartment", "2015/12", "Executives and Other Criminals"),
    ("mpxmas_604490", "2015/12", "Festive Surprise 2015"),
    ("mpjanuary2016", "2016/01", "January 2016 Update"),
    ("mpvalentines2", "2016/02", "Be My Valentine"),
    ("mplowrider2", "2016/03", "Lowriders: Custom Classics"),
    (
        "mpexecutive",
        "2016/06",
        "Further Adventures in Finance and Felony",
    ),
    ("mpstunt", "2016/07", "Cunning Stunts"),
    ("mpbiker", "2016/10", "Bikers"),
    ("mpimportexport", "2016/12", "Import/Export"),
    ("mpspecialraces", "2017/03", "Special Vehicle Circuit"),
    ("mpgunrunning", "2017/06", "Gunrunning"),
    ("mpsmuggler", "2017/08", "Smuggler's Run"),
    ("mpairraces", "2017/10", "Transform and Air Races"),
    ("mpchristmas2017", "2017/12", "The Doomsday Heist"),
    (
        "mpassault",
        "2018/03",
        "Southern San Andreas Super Sport Series",
    ),
    ("mpbattle", "2018/07", "After Hours"),
    ("mpchristmas2018", "2018/12", "Arena War"),
    ("mpvinewood", "2019/07", "The Diamond Casino & Resort"),
    ("mpheist3", "2019/12", "The Diamond Casino Heist"),
    ("mpsum", "2020/08", "Los Santos Summer Special"),
    ("mpheist4", "2020/12", "The Cayo Perico Heist"),
    ("mptuner", "2021/07", "Los Santos Tuners"),
    ("mpsecurity", "2021/12", "The Contract"),
    ("mpg9ec", "2022/03", "Expanded and Enhanced"),
    ("mpsum2", "2022/07", "The Criminal Enterprises"),
    ("mpchristmas3", "2022/12", "Los Santos Drug Wars"),
    ("mp2023_01", "2023/06", "San Andreas Mercenaries"),
    ("mp2023_02", "2023/12", "The Chop Shop"),
    ("mp2024_01", "2024/06", "Bottom Dollar Bounties"),
    ("mp2024_02", "2024/12", "Agents of Sabotage"),
    ("mp2025_01", "2025/07", "Money Fronts"),
    ("mp2025_02", "2025/12", "A Safehouse In The Hills"),
    ("mp2026_01", "2026/07", "The Kortz Center Heist"),
];

/// Pack name used for the base game (no DLC pack).
pub const BASE_GAME: &str = "basegame";

/// Release month and title of a pack. `_g9ec` packs (Enhanced edition extras) take their
/// update's date with "Gen9 Exclusive Content" after the title.
pub fn info(pack: &str) -> Option<(String, String)> {
    let (base, g9) = match pack.strip_suffix("_g9ec") {
        Some(b) => (b, true),
        None => (pack, false),
    };
    let (_, date, title) = PACKS.iter().find(|p| p.0 == base)?;
    let title = if g9 {
        format!("{title} Gen9 Exclusive Content")
    } else {
        (*title).to_string()
    };
    Some(((*date).to_string(), title))
}

/// Label of a pack for the filter: `(2024/12) Agents of Sabotage`, `Base game`, the title
/// update packs, or the pack name.
pub fn label(pack: &str) -> String {
    if pack == BASE_GAME {
        return "Base game".into();
    }
    if let Some(n) = pack
        .strip_prefix("patchday")
        .and_then(|r| r.strip_suffix("ng"))
        .filter(|n| n.chars().all(|c| c.is_ascii_digit()))
    {
        return format!("Title update {n}");
    }
    match info(pack) {
        Some((date, title)) => format!("({date}) {title}"),
        None => pack.to_string(),
    }
}

/// Sort key: newest release first, then the packs without a date, then the base game.
pub fn sort_key(pack: &str) -> (u8, std::cmp::Reverse<String>, String) {
    if pack == BASE_GAME {
        return (2, std::cmp::Reverse(String::new()), String::new());
    }
    match info(pack) {
        Some((date, _)) => (0, std::cmp::Reverse(date), pack.to_string()),
        None => (1, std::cmp::Reverse(String::new()), pack.to_string()),
    }
}

/// The pack of a DLC filter written as a pack name (`mp2024_02`), an update title or part of it
/// (`agents of sabotage`, `cayo`), or `base game`. `None` when nothing matches.
pub fn find_pack<'a>(query: &str, packs: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return None;
    }
    if q == "base" || q == "base game" || q == BASE_GAME {
        return Some(BASE_GAME.into());
    }
    let packs: Vec<&str> = packs.into_iter().collect();
    if let Some(p) = packs.iter().find(|p| p.eq_ignore_ascii_case(&q)) {
        return Some((*p).to_string());
    }
    packs
        .iter()
        .find(|p| label(p).to_ascii_lowercase().contains(&q))
        .map(|p| (*p).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_name_the_update_and_its_month() {
        assert_eq!(label("mp2024_02"), "(2024/12) Agents of Sabotage");
        assert_eq!(
            label("mp2025_02_g9ec"),
            "(2025/12) A Safehouse In The Hills Gen9 Exclusive Content"
        );
        assert_eq!(label("patchday27ng"), "Title update 27");
        assert_eq!(label("basegame"), "Base game");
        assert_eq!(label("mysterypack"), "mysterypack");
    }

    #[test]
    fn newest_first_base_game_last() {
        let mut v = vec!["basegame", "mpheist", "zzz", "mp2026_01"];
        v.sort_by_key(|p| sort_key(p));
        assert_eq!(v, ["mp2026_01", "mpheist", "zzz", "basegame"]);
    }

    #[test]
    fn packs_are_found_by_name_or_title() {
        let packs = ["mpheist4", "mp2024_02", "basegame"];
        assert_eq!(find_pack("cayo", packs).as_deref(), Some("mpheist4"));
        assert_eq!(find_pack("MP2024_02", packs).as_deref(), Some("mp2024_02"));
        assert_eq!(
            find_pack("agents of sabotage", packs).as_deref(),
            Some("mp2024_02")
        );
        assert_eq!(find_pack("base game", packs).as_deref(), Some("basegame"));
        assert_eq!(find_pack("kortz", packs), None);
    }
}
