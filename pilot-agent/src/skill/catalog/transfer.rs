//! An explicit import copies only the field order and control roles.
//! The current task supplies all values, authority and the destination.
use super::*;

pub(super) fn prepare(
    source: &Path,
    mapping: Vec<(String, String)>,
    task: &Task,
    scope: Scope,
    anchor: (String, String),
    obs: &Observation,
) -> Result<Skill> {
    let raw = fs::read(source).map_err(|_| "skill_path_error")?;
    let Plan::Controls(skill) = serde_json::from_slice(&raw).map_err(|_| "invalid_skill")? else {
        return Err("invalid_transfer");
    };
    adapt(skill, mapping, task, scope, anchor, obs)
}

fn adapt(
    mut skill: Skill,
    mapping: Vec<(String, String)>,
    task: &Task,
    scope: Scope,
    anchor: (String, String),
    obs: &Observation,
) -> Result<Skill> {
    let scoped = |s| matches!(s, Scope::Application(_) | Scope::Web(_));
    if !scoped(scope)
        || !scoped(skill.scope)
        || skill.version != 1
        || skill.expect != task.expect
        || mapping.len() != task.allow.set_text.len()
        || skill.steps.len() != mapping.len() + 1
    {
        return Err("invalid_transfer");
    }
    let Some((StepSpec::Invoke { name, .. }, fields)) = skill.steps.split_last_mut() else {
        return Err("invalid_transfer");
    };
    if task.allow.invoke.as_slice() != [name.as_str()] {
        return Err("invalid_transfer");
    }
    let mut names = BTreeMap::new();
    let mut targets = BTreeSet::new();
    for (from, to) in mapping {
        if !valid(&from)
            || !task.allow.set_text.contains(&to)
            || !targets.insert(to.clone())
            || names.insert(from, to).is_some()
        {
            return Err("invalid_transfer");
        }
    }
    for step in fields {
        let StepSpec::SetText { name, .. } = step else {
            return Err("invalid_transfer");
        };
        *name = names.remove(name).ok_or("invalid_transfer")?;
    }
    skill.scope = scope;
    skill.anchor = Anchor {
        role: anchor.0,
        name: anchor.1,
    };
    skill.anchor.check(obs)?;
    if drift(&skill, obs)? {
        return Err("skill_layout_changed");
    }
    Ok(skill)
}

// Keep distinct concepts distinct even when their labels share words.
// No substring, positional, or "last remaining field" guesses.
fn concept(label: &str) -> String {
    let key = label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    match key.as_str() {
        "城市" => "city",
        "国家" => "country",
        "公司" => "company",
        "团队" => "team",
        "部门" => "department",
        "姓名" => "full name",
        "电子邮箱" | "邮箱" | "e-mail" | "email address" => "email",
        "邮政编码" | "邮编" => "postal code",
        "电话" | "电话号码" | "phone number" => "phone",
        "草稿" => "draft",
        "目的地" => "destination",
        _ => return key,
    }
    .into()
}

// Only the operator supplies the glossary. Each normalized concept belongs
// to one group, and distinct built-in concepts can never be combined.
pub(super) fn aliases(groups: &[Vec<String>]) -> Result<BTreeMap<String, String>> {
    if !(1..=32).contains(&groups.len()) {
        return Err("invalid_field_aliases");
    }
    let mut map = BTreeMap::new();
    for group in groups {
        if !(2..=8).contains(&group.len()) {
            return Err("invalid_field_aliases");
        }
        let mut known = false;
        for label in group {
            if label.trim().is_empty() || label.len() > 256 || label.chars().any(char::is_control) {
                return Err("invalid_field_aliases");
            }
            let key = concept(label);
            if matches!(
                key.as_str(),
                "city"
                    | "country"
                    | "company"
                    | "team"
                    | "department"
                    | "full name"
                    | "email"
                    | "postal code"
                    | "phone"
                    | "draft"
                    | "destination"
            ) {
                if known {
                    return Err("invalid_field_aliases");
                }
                known = true;
            }
            if map.insert(key, concept(&group[0])).is_some() {
                return Err("invalid_field_aliases");
            }
        }
    }
    Ok(map)
}

pub(super) fn discover(
    dir: &Path,
    task: &Task,
    scope: Scope,
    anchor: (String, String),
    obs: &Observation,
    aliases: &BTreeMap<String, String>,
) -> Result<Skill> {
    let resolve = |label: &str| {
        let key = concept(label);
        aliases.get(&key).cloned().unwrap_or(key)
    };
    let mut targets = BTreeMap::new();
    for name in &task.allow.set_text {
        if targets.insert(resolve(name), name).is_some() {
            return Err("ambiguous_transfer");
        }
    }
    let mut candidates = scan(dir, None, |id, _, plan| {
        let Plan::Controls(skill) = plan else {
            return Ok(None);
        };
        if !matches!(skill.scope, Scope::Web(_) | Scope::Application(_))
            || skill.scope == scope
            || skill.version != 1
            || skill.expect != task.expect
            || !skill.matches_anchor(&anchor.0, &anchor.1)
            || skill.steps.len() != targets.len() + 1
        {
            return Ok(None);
        }
        let Some((StepSpec::Invoke { name: button, .. }, fields)) = skill.steps.split_last() else {
            return Ok(None);
        };
        if task.allow.invoke.as_slice() != [button.as_str()] {
            return Ok(None);
        }
        let mut names = BTreeSet::new();
        let mut used = BTreeSet::new();
        let mut mapping = vec![];
        for step in fields {
            let StepSpec::SetText { name, .. } = step else {
                return Ok(None);
            };
            let Some(&to) = targets.get(&resolve(name)) else {
                return Ok(None);
            };
            if !used.insert(to) {
                return Ok(None);
            }
            names.insert(name);
            mapping.push((name.clone(), to.clone()));
        }
        if id != fingerprint(&("form-v1", skill.scope, names, button, &skill.expect)) {
            return Ok(None);
        }
        Ok(Some((skill, mapping)))
    })?;
    if candidates.len() > 1 {
        return Err("ambiguous_transfer");
    }
    let (skill, mapping) = candidates.pop().ok_or("no_matching_form")?;
    adapt(skill, mapping, task, scope, anchor, obs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_cannot_merge_or_overlap() {
        for groups in [
            vec![],
            vec![vec!["A"]],
            vec![vec!["Country", "城市"]],
            vec![vec!["City", "  CITY"]],
            vec![vec!["City", "area"], vec!["Area", "x"]],
            vec![vec!["A", "x\ny"]],
        ] {
            let groups: Vec<Vec<String>> = groups
                .into_iter()
                .map(|g| g.into_iter().map(String::from).collect())
                .collect();
            assert_eq!(aliases(&groups).unwrap_err(), "invalid_field_aliases");
        }
    }
}
