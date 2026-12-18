use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MergePolicy {
    Ask,
    KeepLocal,
    KeepUpstream,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MergeChoice {
    #[default]
    None,
    Local,
    Upstream,
    Edit,
    Abort,
}

pub trait ConflictResolver {
    fn resolve(&mut self, description: &str, editable_path: Option<&Path>) -> MergeChoice;
}

pub struct PolicyResolver {
    policy: MergePolicy,
}

impl PolicyResolver {
    pub fn new(policy: MergePolicy) -> Self {
        Self { policy }
    }
}

impl ConflictResolver for PolicyResolver {
    fn resolve(&mut self, _description: &str, _editable_path: Option<&Path>) -> MergeChoice {
        match self.policy {
            MergePolicy::Ask => MergeChoice::None,
            MergePolicy::KeepLocal => MergeChoice::Local,
            MergePolicy::KeepUpstream => MergeChoice::Upstream,
        }
    }
}
