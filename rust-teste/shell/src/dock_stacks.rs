use std::collections::HashSet;
use std::fmt::Write as _;

const HEADER: &str = "WacOS dock app stacks 1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppStack {
    pub anchor: String,
    pub front: String,
    pub members: Vec<String>,
}

impl AppStack {
    fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        if !keep(&self.front) {
            let front = self
                .members
                .iter()
                .position(|id| id == &self.front)
                .unwrap_or_default();
            if let Some(next) = self.members[front..]
                .iter()
                .chain(&self.members[..front])
                .find(|id| keep(id))
            {
                self.front.clone_from(next);
            }
        }
        self.members.retain(|id| keep(id));
        if let Some(anchor) = self.members.first() {
            self.anchor.clone_from(anchor);
        }
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct StackModel {
    stacks: Vec<AppStack>,
}

impl StackModel {
    pub fn load() -> Self {
        crate::apps::ler_texto(&(crate::apps::data_dir() + "\\dock-stacks.txt"))
            .map(|text| Self::decode(&text))
            .unwrap_or_default()
    }

    pub fn save(&self) {
        crate::apps::gravar_texto(
            &(crate::apps::data_dir() + "\\dock-stacks.txt"),
            &self.encode(),
        );
    }

    pub fn stack_for(&self, id: &str) -> Option<&AppStack> {
        self.index(id).map(|index| &self.stacks[index])
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.stacks
            .iter()
            .position(|stack| stack.members.iter().any(|member| member == id))
    }

    pub fn group(&mut self, source: &str, target: &str) -> bool {
        if source.is_empty() || target.is_empty() || source == target {
            return false;
        }
        if self
            .stack_for(target)
            .is_some_and(|stack| stack.members.iter().any(|id| id == source))
        {
            return false;
        }
        self.remove(source);
        if let Some(index) = self.index(target) {
            self.stacks[index].members.push(source.into());
        } else {
            self.stacks.push(AppStack {
                anchor: target.into(),
                front: target.into(),
                members: vec![target.into(), source.into()],
            });
        }
        true
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let Some(index) = self.index(id) else {
            return false;
        };
        let stack = &mut self.stacks[index];
        stack.retain(|member| member != id);
        if stack.members.len() < 2 {
            self.stacks.remove(index);
        }
        true
    }

    pub fn ungroup(&mut self, id: &str) -> bool {
        let Some(index) = self.index(id) else {
            return false;
        };
        self.stacks.remove(index);
        true
    }

    pub fn select(&mut self, id: &str) -> bool {
        let Some(index) = self.index(id) else {
            return false;
        };
        let stack = &mut self.stacks[index];
        if stack.front == id {
            return false;
        }
        stack.front = id.into();
        true
    }

    pub fn cycle(&mut self, id: &str, steps: i32) -> bool {
        let Some(index) = self.index(id) else {
            return false;
        };
        let stack = &mut self.stacks[index];
        let current = stack
            .members
            .iter()
            .position(|member| member == &stack.front)
            .unwrap_or_default();
        let next =
            (current as i64 + i64::from(steps)).rem_euclid(stack.members.len() as i64) as usize;
        if current == next {
            return false;
        }
        stack.front.clone_from(&stack.members[next]);
        true
    }

    pub fn reconcile<'a>(&mut self, pinned: impl IntoIterator<Item = &'a str>) -> bool {
        if self.stacks.is_empty() {
            return false;
        }
        let pins: HashSet<_> = pinned.into_iter().collect();
        let mut changed = false;
        self.stacks.retain_mut(|stack| {
            let before = stack.members.len();
            stack.retain(|id| pins.contains(id));
            changed |= before != stack.members.len();
            stack.members.len() >= 2
        });
        changed
    }

    fn encode(&self) -> String {
        let mut text = format!("{HEADER}\n");
        for stack in &self.stacks {
            for (index, id) in std::iter::once(&stack.front)
                .chain(&stack.members)
                .enumerate()
            {
                if index > 0 {
                    text.push('\t');
                }
                for byte in id.bytes() {
                    let _ = write!(text, "{byte:02x}");
                }
            }
            text.push('\n');
        }
        text
    }

    fn decode(text: &str) -> Self {
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return Self::default();
        }
        let mut stacks = Vec::new();
        let mut assigned = HashSet::new();
        for line in lines {
            let Some(ids) = line.split('\t').map(decode_id).collect::<Option<Vec<_>>>() else {
                continue;
            };
            let [front, members @ ..] = ids.as_slice() else {
                continue;
            };
            let unique: HashSet<_> = members.iter().collect();
            if members.len() < 2
                || members.len() != unique.len()
                || !unique.contains(front)
                || members.iter().any(|id| assigned.contains(id))
            {
                continue;
            }
            assigned.extend(members.iter().cloned());
            stacks.push(AppStack {
                anchor: members[0].clone(),
                front: front.clone(),
                members: members.to_vec(),
            });
        }
        Self { stacks }
    }
}

fn decode_id(field: &str) -> Option<String> {
    if field.is_empty()
        || field.len() % 2 != 0
        || !field.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    let bytes = (0..field.len())
        .step_by(2)
        .map(|offset| u8::from_str_radix(&field[offset..offset + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_cycle_and_restore_by_app_identity() {
        let mut model = StackModel::default();
        let target = "C:\\Apps\\café.exe";
        assert!(model.group("aumid:test", target));
        assert!(model.group("id\twith\nseparators", "aumid:test"));
        assert!(!model.group(target, "aumid:test"));
        assert!(model.cycle(target, -1));
        let restored = StackModel::decode(&model.encode());
        assert_eq!(restored, model);
        let stack = restored.stack_for("aumid:test").unwrap();
        assert_eq!(stack.anchor, target);
        assert_eq!(stack.front, "id\twith\nseparators");
        assert_eq!(
            stack.members,
            [target, "aumid:test", "id\twith\nseparators"]
        );
    }

    #[test]
    fn extraction_and_pin_reconciliation_keep_an_ordered_stack() {
        let mut model = StackModel::default();
        assert!(model.group("b", "a"));
        assert!(model.group("c", "a"));
        assert!(model.select("b"));
        assert!(model.remove("a"));
        assert_eq!(model.stack_for("b").unwrap().anchor, "b");
        assert_eq!(model.stack_for("c").unwrap().front, "b");
        assert!(!model.reconcile(["c", "b", "other"]));
        assert!(model.reconcile(["c", "other"]));
        assert!(model.stack_for("c").is_none());
    }

    #[test]
    fn removing_front_selects_its_successor_and_members_can_change_stacks() {
        let mut model = StackModel::default();
        assert!(model.group("b", "a"));
        assert!(model.group("c", "a"));
        assert!(model.select("b"));
        assert!(model.group("b", "d"));
        assert_eq!(model.stack_for("a").unwrap().front, "c");
        assert_eq!(model.stack_for("b").unwrap().members, ["d", "b"]);
        assert!(model.ungroup("d"));
        assert!(model.stack_for("b").is_none());
    }

    #[test]
    fn missing_or_invalid_records_do_not_assign_members() {
        assert_eq!(StackModel::decode(""), StackModel::default());
        assert_eq!(
            StackModel::decode("legacy configuration"),
            StackModel::default()
        );
        let model = StackModel::decode(&format!(
            "{HEADER}\n61\t61\t61\n61\t61\tzz\n61\t61\t62\n63\t62\t63\n"
        ));
        assert_eq!(model.stack_for("a").unwrap().members, ["a", "b"]);
        assert!(model.stack_for("c").is_none());
    }
}
