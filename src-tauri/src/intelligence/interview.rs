//! A live job interview: the kinds of sentences the interviewer says and what
//! follows from each. The classifier names the kind, everything else is
//! decided here.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    HrBehavioral,
    TechnicalExperience,
    TechnicalKnowledge,
    SystemDesign,
    LiveCoding,
    /// The interviewer describes or explains something.
    Statement,
    /// Salary, schedule, the call itself.
    Logistics,
    SmallTalk,
}

impl Category {
    pub const ALL: [Self; 8] = [
        Self::HrBehavioral,
        Self::TechnicalExperience,
        Self::TechnicalKnowledge,
        Self::SystemDesign,
        Self::LiveCoding,
        Self::Statement,
        Self::Logistics,
        Self::SmallTalk,
    ];

    pub fn needs_answer(self) -> bool {
        !matches!(self, Self::Statement | Self::Logistics | Self::SmallTalk)
    }
}
