//! The container unit of `contrib/systemd` gives the agent the directories the compose install
//! renders for it, so the Docker daemon sees the decrypted files the agent writes.

#[cfg(test)]
mod container_unit {
    use aegis_application::RUNTIME_DIRECTORY;

    /// What `aegis install` renders for a rootful host, which `render.rs` compares byte for byte.
    const COMPOSE: &str = include_str!("fixtures/rootful-agent.yaml");

    const UNIT: &str = include_str!("../../../contrib/systemd/aegis-agent.service");

    /// The unit has `directive` on a line of its own, or as an argument of its `docker run`.
    fn has(unit: &str, directive: &str) -> bool {
        unit.lines()
            .map(|line| line.trim().trim_end_matches('\\').trim_end())
            .any(|line| line == directive)
    }

    /// The `directives` the unit lacks.
    fn missing<'all>(unit: &str, directives: &[&'all str]) -> Vec<&'all str> {
        directives
            .iter()
            .copied()
            .filter(|directive| !has(unit, directive))
            .collect()
    }

    #[test]
    fn the_container_unit_mounts_the_runtime_directory_as_the_compose_install_does() {
        let mount = format!("{RUNTIME_DIRECTORY}:{RUNTIME_DIRECTORY}");
        let variable = format!("XDG_RUNTIME_DIR: \"{RUNTIME_DIRECTORY}\"");
        assert!(COMPOSE.contains(&format!("- \"{mount}\"")));
        assert!(COMPOSE.contains(&variable));

        assert!(has(UNIT, &format!("--volume {mount}")));
        assert!(has(
            UNIT,
            &format!("--env XDG_RUNTIME_DIR={RUNTIME_DIRECTORY}")
        ));
    }

    #[test]
    fn systemd_keeps_the_runtime_directory_of_the_container_unit_private_to_root() {
        let name = RUNTIME_DIRECTORY.strip_prefix("/run/").unwrap();
        let directives = [
            "User=root",
            &format!("RuntimeDirectory={name}"),
            "RuntimeDirectoryMode=0700",
            "RuntimeDirectoryPreserve=yes",
        ];
        assert_eq!(missing(UNIT, &directives), Vec::<&str>::new());
    }

    #[test]
    fn systemd_hands_the_state_directory_to_the_user_of_the_container_unit() {
        let directives = [
            "User=root",
            "StateDirectory=aegis",
            "StateDirectoryMode=0750",
            "--volume /var/lib/aegis:/var/lib/aegis",
        ];
        assert_eq!(missing(UNIT, &directives), Vec::<&str>::new());
    }
}
