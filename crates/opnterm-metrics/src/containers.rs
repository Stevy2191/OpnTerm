// SPDX-License-Identifier: GPL-3.0-or-later
//! The containers of a host's Metrics page, in the order and words both
//! clients show them (#84): the apps' Metrics tab and the web page.

use crate::probe::{ContainerState, DockerState};

/// A container's state, in plain words.
pub fn container_text(state: ContainerState) -> String {
    match state {
        ContainerState::Running => "running".into(),
        ContainerState::Healthy => "healthy".into(),
        ContainerState::Unhealthy => "unhealthy".into(),
        ContainerState::Restarting => "restarting".into(),
        ContainerState::Exited(code) => format!("exited ({code})"),
        ContainerState::Paused => "paused".into(),
        ContainerState::Other => "not running".into(),
    }
}

/// One container on the Metrics page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerLine {
    pub name: String,
    pub state: ContainerState,
    /// Needs attention (as on the Dashboard): unhealthy, restarting, or
    /// exited with a non-zero code.
    pub problem: bool,
}

impl ContainerLine {
    /// `ok`, `warn`, `err`, or `muted` for a container that is stopped on
    /// purpose (exited 0) or not running.
    pub fn tone(&self) -> &'static str {
        match self.state {
            _ if self.problem => "err",
            ContainerState::Running | ContainerState::Healthy => "ok",
            ContainerState::Paused => "warn",
            _ => "muted",
        }
    }
}

fn container_problem(state: ContainerState) -> bool {
    match state {
        ContainerState::Unhealthy | ContainerState::Restarting => true,
        ContainerState::Exited(code) => code != 0,
        _ => false,
    }
}

/// The probe's containers, problems first, then by name.
pub fn container_lines(docker: &DockerState) -> Vec<ContainerLine> {
    let DockerState::Containers(cs) = docker else {
        return Vec::new();
    };
    let mut out: Vec<ContainerLine> = cs
        .iter()
        .map(|c| ContainerLine {
            name: c.name.clone(),
            state: c.state,
            problem: container_problem(c.state),
        })
        .collect();
    out.sort_by(|a, b| {
        b.problem
            .cmp(&a.problem)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// The Docker card: "15 of 17 up", and its colour (`err` when one needs
/// attention, `warn` when one is down without needing it).
pub fn docker_summary(lines: &[ContainerLine]) -> Option<(String, &'static str)> {
    if lines.is_empty() {
        return None;
    }
    let up = lines
        .iter()
        .filter(|c| matches!(c.state, ContainerState::Running | ContainerState::Healthy))
        .count();
    let tone = if lines.iter().any(|c| c.problem) {
        "err"
    } else if up < lines.len() {
        "warn"
    } else {
        "ok"
    };
    Some((format!("{up} of {} up", lines.len()), tone))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containers_problems_first_then_by_name() {
        use crate::probe::Container;
        let c = |name: &str, state| Container {
            name: name.into(),
            state,
        };
        let lines = container_lines(&DockerState::Containers(vec![
            c("plex", ContainerState::Running),
            c("certbot", ContainerState::Exited(0)),
            c("Postgres", ContainerState::Healthy),
            c("worker", ContainerState::Exited(137)),
            c("api", ContainerState::Unhealthy),
            c("cache", ContainerState::Paused),
        ]));
        let order: Vec<(&str, &str)> = lines.iter().map(|l| (l.name.as_str(), l.tone())).collect();
        assert_eq!(
            order,
            [
                ("api", "err"),
                ("worker", "err"),
                ("cache", "warn"),
                ("certbot", "muted"),
                ("plex", "ok"),
                ("Postgres", "ok"),
            ]
        );
        assert_eq!(docker_summary(&lines), Some(("2 of 6 up".into(), "err")));
        let quiet = container_lines(&DockerState::Containers(vec![
            c("a", ContainerState::Running),
            c("b", ContainerState::Exited(0)),
        ]));
        assert_eq!(docker_summary(&quiet), Some(("1 of 2 up".into(), "warn")));
        assert_eq!(docker_summary(&[]), None);
        assert!(container_lines(&DockerState::Absent).is_empty());
    }
}
