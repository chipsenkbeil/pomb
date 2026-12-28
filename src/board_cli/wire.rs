use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

/// A value read from an answer, with the JSON it was read from.
#[derive(Debug)]
pub struct Sent<T> {
    /// The value, as far as the command line reads it.
    pub value: T,
    /// The JSON the server sent for it.
    pub raw: Value,
}

impl<'de, T> Deserialize<'de> for Sent<T>
where
    T: DeserializeOwned,
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        let value = T::deserialize(&raw).map_err(serde::de::Error::custom)?;
        Ok(Self { value, raw })
    }
}

/// One entry of the board list.
#[derive(Debug, Deserialize)]
pub struct BoardEntry {
    /// Id of the board.
    pub id: String,
    /// Name of the board.
    pub name: String,
}

/// One board with its columns.
#[derive(Debug, Deserialize)]
pub struct BoardDetail {
    /// The columns, left to right.
    #[serde(default)]
    pub columns: Vec<Column>,
}

/// One column of a board.
#[derive(Debug, Deserialize)]
pub struct Column {
    /// Id of the column.
    pub id: String,
    /// Name of the column.
    pub name: String,
    /// Whether cards in the column count as done.
    #[serde(default)]
    pub is_done: bool,
}

/// The cards and the size palette of a board.
#[derive(Debug, Deserialize)]
pub struct Export {
    /// The cards, in export order.
    #[serde(default)]
    pub tasks: Vec<Sent<Task>>,
    /// The palette colors.
    #[serde(default)]
    pub colors: Vec<Color>,
    /// Every account on the board, the owner first.
    #[serde(default)]
    pub users: Vec<User>,
}

/// One account on the board.
#[derive(Debug, Deserialize)]
pub struct User {
    /// Id of the member.
    pub id: String,
    /// Username of the member.
    #[serde(default)]
    pub username: String,
}

/// One color of a board's palette.
#[derive(Debug, Deserialize)]
pub struct Color {
    /// Id of the color.
    pub id: String,
    /// Palette word such as `red`.
    #[serde(default)]
    pub value: String,
    /// Size label the board gives the color.
    #[serde(default)]
    pub label: String,
}

/// One card as the board export sends it.
#[derive(Debug, Deserialize)]
pub struct Task {
    /// Id of the card.
    pub id: String,
    /// Name of the card.
    #[serde(default)]
    pub name: String,
    /// Id of the column the card is in.
    #[serde(default)]
    pub column_id: String,
    /// Description of the card, if it has one.
    #[serde(default)]
    pub description: Option<String>,
    /// Id of the palette color the card has, if any.
    #[serde(default)]
    pub color_id: Option<String>,
    /// Labels of the card.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Outcomes of the card.
    #[serde(default)]
    pub subtasks: Vec<Subtask>,
    /// Files attached to the card.
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    /// Who holds the card, with the lease that ends the hold.
    #[serde(default)]
    pub owner: Option<Owner>,
    /// Count of holds the card has had, which is zero for an owner that never took a lease.
    #[serde(default)]
    pub claim_fence: u64,
    /// Custom field values by key.
    #[serde(default)]
    pub fields: Map<String, Value>,
}

/// One outcome of a card.
#[derive(Debug, Deserialize)]
pub struct Subtask {
    /// Id of the outcome.
    pub id: String,
    /// Name of the outcome.
    #[serde(default)]
    pub name: String,
    /// Whether the outcome is ticked.
    #[serde(default)]
    pub done: bool,
}

/// What the server reports about its build that the command line needs.
#[derive(Debug, Deserialize)]
pub struct ServerLimits {
    /// The most bytes one attachment file may hold.
    pub max_attachment_bytes: u64,
}

/// One file attached to a card.
#[derive(Debug, Deserialize)]
pub struct Attachment {
    /// Id of the attachment.
    pub id: String,
    /// File name.
    #[serde(default)]
    pub name: String,
    /// Size in bytes.
    #[serde(default)]
    pub size: u64,
}

/// The holder of a card and the lease that ends the hold.
#[derive(Debug, Deserialize)]
pub struct Owner {
    /// Who holds the card.
    pub holder: Holder,
    /// When the lease ends, as RFC 3339, or null for a lease that never ends.
    #[serde(default)]
    pub lease_expires_at: Option<String>,
}

/// Who holds a card.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Holder {
    /// A member, by user id.
    Human {
        /// Id of the member.
        id: String,
    },
    /// An agent, by the name it sent.
    Agent {
        /// Name of the agent.
        name: String,
    },
}

/// The family of a card.
#[derive(Debug, Deserialize)]
pub struct TaskDetail {
    /// The umbrella the card is part of, if any.
    #[serde(default)]
    pub parent: Option<Parent>,
    /// How many children are done.
    #[serde(default)]
    pub children_done: usize,
    /// How many children the card has.
    #[serde(default)]
    pub children_total: usize,
    /// Whether the card is a plain task or an epic.
    #[serde(default)]
    pub kind: TaskKind,
    /// Whether the epic is closed. Always false for a task.
    #[serde(default)]
    pub closed: bool,
}

/// What a task is, as the server names it.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    /// A plain task.
    #[default]
    Task,
    /// An epic that groups child cards.
    Epic,
}

/// The umbrella a card is part of.
#[derive(Debug, Deserialize)]
pub struct Parent {
    /// Id of the umbrella card.
    pub id: String,
    /// Name of the umbrella card.
    #[serde(default)]
    pub name: String,
}

/// One comment on a card.
#[derive(Debug, Deserialize)]
pub struct Comment {
    /// Id of the comment.
    pub id: String,
    /// Who wrote it, as the writer named themselves.
    #[serde(default)]
    pub author: Option<String>,
    /// Text of the comment.
    #[serde(default)]
    pub body: String,
    /// When it was written, as RFC 3339.
    #[serde(default)]
    pub created_at: String,
    /// Kind of credential that wrote it: `user`, `api_token` or `system`.
    #[serde(default)]
    pub actor_kind: Option<String>,
    /// Name of the API token that wrote it, if one did.
    #[serde(default)]
    pub token_name: Option<String>,
    /// Kind the writer tagged it with, such as `status`.
    #[serde(default)]
    pub kind: Option<String>,
}

/// The card a create request made.
#[derive(Debug, Deserialize)]
pub struct Created {
    /// Id of the card.
    pub id: String,
}

/// The labels a card holds after an edit.
#[derive(Debug, Deserialize)]
pub struct TaskLabels {
    /// Labels of the card.
    #[serde(default)]
    pub labels: Vec<String>,
}
