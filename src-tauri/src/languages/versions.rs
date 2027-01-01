//! Versions of a language, and the ways projects ask for one: `^8.2`, `>=3.9,<3.13`, `~> 3.3`,
//! `v22.14.0`, `lts/*`. Each ecosystem writes these a little differently; `Dialect` says how.

/// A released version: 8.3.14. Parts that weren't given are 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(pub [u32; 3]);

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0[0], self.0[1], self.0[2])
    }
}

impl Version {
    /// The version `text` starts with, and how many of its parts were given. None for anything
    /// that isn't a plain release, such as a preview (`3.15.0rc1`) or a name.
    pub fn read(text: &str) -> Option<(Self, usize)> {
        let text = text.trim().trim_start_matches(['v', 'V', '=']);
        let numbers = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
        let (numbers, rest) = text.split_at(numbers);
        // Homebrew's rebuilds (8.4.5_1) and Ruby's old patch levels (2.0.0-p648) are releases.
        let released = rest.is_empty() || rest.starts_with(['_', '+']) || rest.strip_prefix("-p").is_some_and(|level| level.starts_with(|c: char| c.is_ascii_digit()));
        if !released {
            return None;
        }
        let mut parts = [0; 3];
        let mut given = 0;
        for part in numbers.split('.') {
            let number = part.parse().ok()?;
            if given < parts.len() {
                parts[given] = number;
                given += 1;
            }
        }
        (given > 0).then_some((Self(parts), given))
    }

    /// The first version after every one that starts with the first `given` parts of this one.
    fn after(self, given: usize) -> Self {
        let [major, minor, patch] = self.0;
        Self(match given {
            0 | 1 => [major.saturating_add(1), 0, 0],
            2 => [major, minor.saturating_add(1), 0],
            _ => [major, minor, patch.saturating_add(1)],
        })
    }
}

/// How an ecosystem writes what it asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// `package.json`: `~18.2` stays within 18.2, `>18` starts at 19, `<=18` takes all of 18.
    Npm,
    /// Composer, Bundler and Python's packaging: `~8.2` (also `~>` and `~=`) goes up to 9.
    Other,
}

/// The versions from `from` up to, but not including, `below`, without those in `not`.
#[derive(Debug, Clone, PartialEq)]
struct Range {
    from: Version,
    below: Option<Version>,
    not: Vec<(Version, Version)>,
}

impl Range {
    const ALL: Self = Self { from: Version([0, 0, 0]), below: None, not: Vec::new() };

    fn has(&self, version: Version) -> bool {
        version >= self.from && self.below.is_none_or(|below| version < below) && !self.not.iter().any(|(from, below)| version >= *from && version < *below)
    }

    fn start_at(&mut self, from: Version) {
        self.from = self.from.max(from);
    }

    fn end_before(&mut self, below: Version) {
        self.below = Some(self.below.map_or(below, |known| known.min(below)));
    }
}

/// What a project asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Wanted {
    /// Any version in one of these ranges.
    Ranges(Ranges),
    /// One version, as far as it was given: 22, or 22.14.0.
    Pinned(Version, usize),
    /// Node's newest long-term release.
    Lts,
    /// Whatever the login shell has: `system`.
    AsShell,
}

/// Ranges a version may be in; one is enough.
#[derive(Debug, Clone, PartialEq)]
pub struct Ranges(Vec<Range>);

/// Node's long-term releases by the names `.nvmrc` may call them.
const LTS_NAMES: &[(&str, u32)] =
    &[("argon", 4), ("boron", 6), ("carbon", 8), ("dubnium", 10), ("erbium", 12), ("fermium", 14), ("gallium", 16), ("hydrogen", 18), ("iron", 20), ("jod", 22), ("krypton", 24)];

/// How well a version fits what was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// Not the patch that was pinned, but of the same line: 22.20.0 for 22.14.0.
    Close,
    Exact,
}

impl Wanted {
    /// What a version manager's file pins: `22`, `v22.14.0`, `lts/iron`, `ruby-3.3.0`. None for
    /// what Vixen doesn't know, such as another implementation (`pypy3.10`).
    pub fn pinned(text: &str) -> Option<Self> {
        let text = text.trim();
        match text.to_ascii_lowercase().as_str() {
            "system" => return Some(Self::AsShell),
            "latest" | "node" | "current" | "stable" => return Some(Self::Ranges(Ranges(vec![Range::ALL]))),
            "lts" | "lts/*" | "--lts" => return Some(Self::Lts),
            _ => {}
        }
        if let Some(name) = text.strip_prefix("lts/").or_else(|| text.strip_prefix("lts-")) {
            let (_, major) = LTS_NAMES.iter().find(|(known, _)| known.eq_ignore_ascii_case(name))?;
            return Some(Self::Pinned(Version([*major, 0, 0]), 1));
        }
        let plain = ["ruby-", "cpython-", "node-", "go"].iter().find_map(|prefix| text.strip_prefix(prefix)).unwrap_or(text);
        if let Some((version, given)) = Version::read(plain) {
            return Some(Self::Pinned(version, given));
        }
        // mise and `.nvmrc` files also hold ranges, such as `^22` or `22.x`.
        Self::ranges(plain, Dialect::Npm)
    }

    /// What a package file asks for: `^8.2 || ^9`, `>=3.9,<3.13`. None when it can't be read.
    pub fn ranges(text: &str, dialect: Dialect) -> Option<Self> {
        let ranges = text.split('|').map(str::trim).filter(|part| !part.is_empty()).map(|part| range(part, dialect)).collect::<Option<Vec<Range>>>()?;
        (!ranges.is_empty()).then_some(Self::Ranges(Ranges(ranges)))
    }

    /// The version from `version` up: a `go` line in `go.mod`.
    pub fn at_least(version: Version) -> Self {
        Self::Ranges(Ranges(vec![Range { from: version, ..Range::ALL }]))
    }

    /// Whether `version` fits, and how well. `line` is how many parts make a line of the
    /// language: 1 for Node, 2 for the others.
    pub fn fit(&self, version: Version, line: usize) -> Option<Fit> {
        let within = |pinned: Version, given: usize| version.0[..given.min(3)] == pinned.0[..given.min(3)];
        match self {
            Self::Ranges(ranges) => ranges.0.iter().any(|range| range.has(version)).then_some(Fit::Exact),
            Self::Pinned(pinned, given) if within(*pinned, *given) => Some(Fit::Exact),
            Self::Pinned(pinned, given) => (*given > line && within(*pinned, line)).then_some(Fit::Close),
            Self::Lts => version.0[0].is_multiple_of(2).then_some(Fit::Exact),
            Self::AsShell => None,
        }
    }
}

/// One range: comparisons that must all hold, separated by spaces or commas.
fn range(text: &str, dialect: Dialect) -> Option<Range> {
    let mut range = Range::ALL;
    // `8.1 - 8.3`: the spaces tell it from a version with a dash in it.
    if let Some((from, to)) = text.split_once(" - ") {
        let ((from, _), (to, given)) = (Version::read(from)?, Version::read(to)?);
        range.start_at(from);
        range.end_before(to.after(given));
        return Some(range);
    }
    let is_operator = |c: char| "<>=!~^".contains(c);
    let mut rest = text.trim();
    while !rest.is_empty() {
        let (operator, after) = rest.split_at(rest.find(|c| !is_operator(c)).unwrap_or(rest.len()));
        let after = after.trim_start();
        let (version, next) = after.split_at(after.find(|c: char| c.is_whitespace() || c == ',' || is_operator(c)).unwrap_or(after.len()));
        compare(&mut range, operator, version, dialect)?;
        rest = next.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
    }
    Some(range)
}

/// Narrow `range` to what `operator` `version` takes.
fn compare(range: &mut Range, operator: &str, version: &str, dialect: Dialect) -> Option<()> {
    // Composer's `@stable` and the like say nothing about the version itself.
    let version = version.split('@').next().unwrap_or(version);
    let plain = version.trim_end_matches(['*', 'x', 'X', '.']);
    let wildcard = plain.len() != version.len();
    if plain.is_empty() {
        return wildcard.then_some(());
    }
    let (version, given) = Version::read(plain)?;
    let npm = dialect == Dialect::Npm;
    match operator {
        // A version as it is takes every release of it: nobody means 8.3.0 alone by `8.3`.
        "" | "=" | "==" | "===" => {
            range.start_at(version);
            range.end_before(version.after(given));
        }
        "!=" => range.not.push((version, version.after(given))),
        ">=" => range.start_at(version),
        ">" => range.start_at(version.after(if npm { given } else { 3 })),
        "<" => range.end_before(version),
        "<=" => range.end_before(version.after(if npm || wildcard { given } else { 3 })),
        "^" => {
            range.start_at(version);
            range.end_before(version.after(1));
        }
        "~" | "~>" | "~=" => {
            range.start_at(version);
            range.end_before(version.after(if npm { given.min(2) } else { given.saturating_sub(1).max(1) }));
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::read(text).unwrap().0
    }

    /// Which of `versions` fit what was asked.
    fn fitting<'a>(wanted: &Wanted, versions: &[&'a str]) -> Vec<&'a str> {
        versions.iter().filter(|text| wanted.fit(version(text), 2).is_some()).copied().collect()
    }

    #[test]
    fn reads_releases_and_leaves_previews_and_names() {
        assert_eq!(Version::read("v22.14.0"), Some((Version([22, 14, 0]), 3)));
        assert_eq!(Version::read("8.4.5_1"), Some((Version([8, 4, 5]), 3)));
        assert_eq!(Version::read("3.3"), Some((Version([3, 3, 0]), 2)));
        assert_eq!(Version::read("2.0.0-p648"), Some((Version([2, 0, 0]), 3)));
        for text in ["3.15.0rc1", "23.0.0-nightly2024", "latest", "", "8..3", "99999999999"] {
            assert_eq!(Version::read(text), None, "{text}");
        }
    }

    #[test]
    fn package_files_ask_in_their_own_dialects() {
        let other = |text| Wanted::ranges(text, Dialect::Other).unwrap();
        let npm = |text| Wanted::ranges(text, Dialect::Npm).unwrap();
        let php = ["7.4.33", "8.1.34", "8.2.0", "8.2.37", "8.3.5", "8.4.5", "9.0.0"];
        assert_eq!(fitting(&other("^8.2"), &php), ["8.2.0", "8.2.37", "8.3.5", "8.4.5"]);
        assert_eq!(fitting(&other("~8.2.0"), &php), ["8.2.0", "8.2.37"]);
        assert_eq!(fitting(&other("~8.2"), &php), ["8.2.0", "8.2.37", "8.3.5", "8.4.5"]);
        assert_eq!(fitting(&other("^7.4 || ^8.3"), &php), ["7.4.33", "8.3.5", "8.4.5"]);
        assert_eq!(fitting(&other("^7.4|8.1.*"), &php), ["7.4.33", "8.1.34"]);
        assert_eq!(fitting(&other(">=8.1 <8.3"), &php), ["8.1.34", "8.2.0", "8.2.37"]);
        assert_eq!(fitting(&other("8.1 - 8.2"), &php), ["8.1.34", "8.2.0", "8.2.37"]);
        assert_eq!(fitting(&other(">= 8.1, < 8.3, != 8.2.0"), &php), ["8.1.34", "8.2.37"]);
        assert_eq!(fitting(&other("*"), &php), php);

        let python = ["3.9.1", "3.11.2", "3.11.9", "3.12.0", "4.0.0"];
        assert_eq!(fitting(&other("~=3.11"), &python), ["3.11.2", "3.11.9", "3.12.0"]);
        assert_eq!(fitting(&other("~=3.11.5"), &python), ["3.11.9"]);
        assert_eq!(fitting(&other("==3.11.*"), &python), ["3.11.2", "3.11.9"]);
        assert_eq!(fitting(&other("~> 3.11"), &python), ["3.11.2", "3.11.9", "3.12.0"], "Bundler's");

        let node = ["18.2.1", "18.20.8", "19.0.0", "20.11.0", "22.14.0"];
        assert_eq!(fitting(&npm("~18.2"), &node), ["18.2.1"]);
        assert_eq!(fitting(&npm(">18"), &node), ["19.0.0", "20.11.0", "22.14.0"]);
        assert_eq!(fitting(&npm("<=18"), &node), ["18.2.1", "18.20.8"]);
        assert_eq!(fitting(&npm("18.x || >=22"), &node), ["18.2.1", "18.20.8", "22.14.0"]);
    }

    #[test]
    fn what_cant_be_read_is_never_guessed_at() {
        for text in ["", "abc", ">=abc", "dev-main", "=>8", "^"] {
            assert_eq!(Wanted::ranges(text, Dialect::Other), None, "{text}");
        }
        for text in ["pypy3.10-7.3", "lts/unheard-of", "ref:master", "path:~/php"] {
            assert_eq!(Wanted::pinned(text), None, "{text}");
        }
    }

    #[test]
    fn a_pinned_patch_fits_itself_best_and_its_line_closely() {
        let pinned = Wanted::pinned("v22.14.0").unwrap();
        assert_eq!(pinned.fit(version("22.14.0"), 1), Some(Fit::Exact));
        assert_eq!(pinned.fit(version("22.20.0"), 1), Some(Fit::Close));
        assert_eq!(pinned.fit(version("24.0.0"), 1), None);
        let pinned = Wanted::pinned("ruby-3.3.0").unwrap();
        assert_eq!(pinned.fit(version("3.3.6"), 2), Some(Fit::Close));
        assert_eq!(pinned.fit(version("3.4.0"), 2), None);
        assert_eq!(Wanted::pinned("3.12").unwrap().fit(version("3.12.4"), 2), Some(Fit::Exact));
    }

    #[test]
    fn names_for_node_releases_are_known() {
        assert_eq!(Wanted::pinned("lts/Iron"), Some(Wanted::Pinned(Version([20, 0, 0]), 1)));
        assert_eq!(Wanted::pinned("lts/*"), Some(Wanted::Lts));
        assert_eq!(Wanted::Lts.fit(version("23.1.0"), 1), None);
        assert_eq!(Wanted::pinned("system"), Some(Wanted::AsShell));
        assert!(Wanted::pinned("node").unwrap().fit(version("25.0.0"), 1).is_some());
    }
}
