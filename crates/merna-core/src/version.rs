#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McVersion {
    pub name: &'static str,
    pub data_version: i32,
}

pub const MC_VERSIONS: &[McVersion] = &[
    McVersion {
        name: "1.18.2",
        data_version: 2975,
    },
    McVersion {
        name: "1.19.4",
        data_version: 3337,
    },
    McVersion {
        name: "1.20.1",
        data_version: 3465,
    },
    McVersion {
        name: "1.20.4",
        data_version: 3700,
    },
    McVersion {
        name: "1.20.6",
        data_version: 3839,
    },
    McVersion {
        name: "1.21.1",
        data_version: 3955,
    },
    McVersion {
        name: "1.21.4",
        data_version: 4189,
    },
    McVersion {
        name: "1.21.5",
        data_version: 4325,
    },
    McVersion {
        name: "1.21.8",
        data_version: 4440,
    },
];

pub const DEFAULT_MCV: &str = "1.18.2";

pub const MIN_DATA_VERSION: i32 = 2975;

pub fn resolve(spec: &str) -> Result<(i32, String), String> {
    let s = spec.trim();
    if s.is_empty() {
        return resolve(DEFAULT_MCV);
    }
    if s.eq_ignore_ascii_case("latest") {
        let v = MC_VERSIONS.last().unwrap();
        return Ok((v.data_version, v.name.to_string()));
    }
    if let Some(v) = MC_VERSIONS.iter().find(|v| v.name == s) {
        return Ok((v.data_version, v.name.to_string()));
    }
    // Family alias: "1.20" picks the newest listed 1.20.x.
    let family = format!("{s}.");
    if let Some(v) = MC_VERSIONS
        .iter()
        .rev()
        .find(|v| v.name.starts_with(&family))
    {
        return Ok((v.data_version, v.name.to_string()));
    }
    if let Ok(n) = s.parse::<i32>() {
        if n < MIN_DATA_VERSION {
            return Err(format!(
                "DataVersion {n} is older than 1.18.2 ({MIN_DATA_VERSION}); merna writes the 1.18+ \
                 world height (−64..320), so older platforms are not supported"
            ));
        }
        let name = MC_VERSIONS
            .iter()
            .find(|v| v.data_version == n)
            .map(|v| v.name.to_string())
            .unwrap_or_else(|| format!("DataVersion {n}"));
        return Ok((n, name));
    }
    let known: Vec<&str> = MC_VERSIONS.iter().map(|v| v.name).collect();
    Err(format!(
        "unknown Minecraft version {spec:?} (known: {}; or a DataVersion number)",
        known.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_names_aliases_and_numbers() {
        assert_eq!(resolve("1.18.2").unwrap(), (2975, "1.18.2".into()));
        assert_eq!(resolve("1.20").unwrap().1, "1.20.6");
        assert_eq!(resolve("latest").unwrap(), (4440, "1.21.8".into()));
        assert_eq!(resolve("3700").unwrap(), (3700, "1.20.4".into()));
        assert!(resolve("1.12.2").is_err());
        assert!(resolve("2000").is_err());
        assert!(resolve("nope").is_err());
    }
}
