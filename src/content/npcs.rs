//! NPC definitions and authored dialogue. Numbers are content keys, never runtime slots.
use super::factions::Faction;
use super::items::ItemId;
use bevy::prelude::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NpcId(pub u16);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FactId(pub u16);

#[derive(Clone, Debug, Default)]
pub struct NpcDefinition {
    pub source_name: String,
    pub display_name: String,
    pub monster_bound: bool,
    pub owns_stock: bool,
    pub merchant: bool,
    /// The character the NPC brings when it joins the party; only NPCs
    /// with one can join (retail `has_group`).
    pub character: Option<NpcCharacter>,
    pub disposition: u8,
    /// How much charming it and making small talk move its disposition.
    pub charm_scale: i8,
    pub talk_scale: i8,
    pub faction: u8,
    /// Whom the NPC knows of, one bit each, when asked where they are.
    pub knows: u32,
    /// How much it takes in bribes before it warms to the party.
    pub trade_pool: u16,
    /// Retail's NPC kind; one kind takes no bribes in kind.
    pub kind: i32,
    /// The regions in which the NPC has a post, which it will not leave to
    /// join.
    pub posts: Vec<u8>,
    /// What must be so before the NPC will join: a fact of the story by
    /// name, and whether it must be set.
    pub joins_when: Option<(&'static str, bool)>,
    /// The average party level before the NPC will join; 0 for any.
    pub min_party_level: u8,
    pub buy_factor: f32,
    pub sell_factor: f32,
    pub accepted_classes: enumset::EnumSet<super::items::EquipClass>,
    pub voice_script: bool,
    pub stock: Vec<StockRule>,
    /// The loot table whose entries the NPC carries, if any.
    pub item_table: Option<u16>,
    /// The purse the party gets when the NPC dies.
    pub gold: u32,
}
/// The character a recruitable NPC brings to the party (retail
/// `W8NpcCharacterTemplate`).
#[derive(Clone, Debug)]
pub struct NpcCharacter {
    pub name: String,
    pub profession: super::characters::Profession,
    pub race: super::characters::Race,
    pub gender: super::characters::Gender,
    /// Index into the portrait table.
    pub portrait: usize,
    pub level: u8,
    pub attributes: enum_map::EnumMap<super::characters::Attribute, u32>,
    pub skills: enum_map::EnumMap<super::characters::Skill, u32>,
    pub spells: Vec<super::spells::SpellId>,
    /// What it wears, in retail's slot order.
    pub equipment: [Option<ItemId>; 12],
    pub backpack: [Option<ItemId>; 8],
    /// Items it keeps when it leaves the party.
    pub wanted: Vec<ItemId>,
}

impl NpcDefinition {
    /// The file of the lines of one going by `name` (retail
    /// `ReloadNpcScriptResources`); their own name, if none is given.
    pub fn script_path(&self, name: Option<&str>) -> String {
        let mut path = String::from("data/npc scripts/");
        self.write_voice_stem(&mut path, name);
        path.push_str(".nsf");
        path
    }
    /// The sound set of one going by `name` (retail
    /// `FormatNpcVoiceSoundPath`).
    pub fn voice_stem(&self, name: Option<&str>) -> String {
        let mut stem = String::new();
        self.write_voice_stem(&mut stem, name);
        stem
    }

    fn write_voice_stem(&self, out: &mut String, name: Option<&str>) {
        out.push_str(if self.voice_script { "voc_" } else { "npc_" });
        let name = name.unwrap_or(&self.display_name);
        if name.is_ascii() {
            out.extend(name.chars().map(|letter| letter.to_ascii_lowercase()));
        } else {
            // Keep full Unicode string case mapping, including contextual sigma.
            out.push_str(&name.to_lowercase());
        }
    }

    /// The sound set it remarks with as a party member (retail
    /// `FormatNpcVoiceSoundPath` for a grouped NPC): `data/sound/pcs/rpc_<name>`.
    pub fn party_voice_stem(&self) -> String {
        format!("rpc_{}", self.source_name.to_lowercase())
    }
}
#[derive(Clone, Debug)]
pub struct StockRule {
    pub item: ItemId,
    pub quantity: u8,
    pub persistent: bool,
}
#[derive(Debug, Default)]
pub struct NpcCatalog(pub Vec<NpcDefinition>);
impl NpcCatalog {
    pub fn get(&self, id: NpcId) -> Option<&NpcDefinition> {
        self.0.get(id.0 as usize)
    }
}
/// The definition of an NPC that exists.
impl std::ops::Index<NpcId> for NpcCatalog {
    type Output = NpcDefinition;
    fn index(&self, id: NpcId) -> &NpcDefinition {
        &self.0[id.0 as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopicCategory {
    Person,
    Item,
    Place,
    Misc,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    Fixed(u16),
    Random {
        first: u16,
        last: u16,
    },
    /// The NPC with this display name takes over the conversation and says
    /// this quote of its own script.
    Speaker {
        npc: String,
        quote: u16,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogueOp {
    /// Retail kind 1 is metadata used by the interaction matcher, not a jump.
    Parent(u16),
    /// An entry the original carries nothing out for (kind 29).
    Inert,
    Next(Response),
    Conditional {
        facts: Vec<(FactId, u8)>,
        response: Response,
    },
    Keywords(Vec<String>),
    Options(std::sync::Arc<[String]>),
    Reply {
        response: u16,
        role: i32,
        words: Vec<String>,
    },
    SetFact(FactId, u8),
    /// Something changes hands once the quote's lines are said.
    Give(Gift),
    /// This quote answers the party offering the item. The NPC keeps what it
    /// asked for and hands back what it only remarks on.
    ItemQuote {
        item: ItemId,
        keeps: bool,
    },
    /// The party answers by typing one of these words, not by choosing.
    KeywordInput(std::sync::Arc<[String]>),
    /// The dialogue closes and the NPC goes back to what it was doing.
    CloseAndResume,
    /// The named NPC, or this one, leaves the party if it is in it.
    LeaveParty {
        npc: Option<String>,
    },
    /// The NPC's monster script carries on from this label; retail ignores
    /// the entry (`None`) when its bound is 4.
    MonsterScriptLabel(Option<String>),
    /// The named NPC's disposition toward the party changes.
    AdjustDisposition {
        npc: String,
        delta: i8,
    },
    /// A party member remarks on the moment with this character event.
    PartyRemark(u16),
    /// A change to a faction's standing. Retail ignores a name it does not
    /// know, such as the shipped `FACTION_HIGARDI`, so none is changed.
    AdjustFaction {
        faction: Option<Faction>,
        delta: i8,
    },
    Close,
    Price {
        gold: u32,
        always: bool,
    },
    Decline(u16),
    Mention {
        category: TopicCategory,
        text: String,
    },
    /// Keep every operand so unsupported mandatory content has an honest diagnostic.
    Unsupported {
        opcode: u8,
        operands: [i32; 3],
        subentries: Vec<(i32, Option<String>)>,
    },
}
/// What a quote hands the party, or takes from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gift {
    Gold(u32),
    /// So much experience for each living member.
    Experience(u32),
    /// An item, identified and at full quantity.
    Item(ItemId),
    /// One of an item leaves the party.
    Take(ItemId),
}
#[derive(Clone, Debug, Default)]
pub struct Quote {
    pub text: Vec<std::sync::Arc<str>>,
    pub operations: Vec<DialogueOp>,
    pub alert: bool,
}
#[derive(Asset, TypePath, Clone, Debug, Default)]
pub struct DialogueScript {
    pub quotes: Vec<Quote>,
}
impl DialogueScript {
    /// The first quote that answers the offered item, and whether the NPC
    /// keeps it (retail `FindNpcScriptItemQuote`).
    pub fn item_quote(&self, offered: ItemId) -> Option<(u16, bool)> {
        self.quotes.iter().enumerate().find_map(|(index, quote)| {
            quote.operations.iter().find_map(|op| match *op {
                DialogueOp::ItemQuote { item, keeps } if item == offered => {
                    Some((index as u16, keeps))
                }
                _ => None,
            })
        })
    }
    pub fn topic(&self, text: &str) -> Option<u16> {
        let text = text.trim();
        self.topic_matching(|word| word.eq_ignore_ascii_case(text))
    }

    /// Match a retail topic made by joining adjacent words with one space,
    /// without writing out the joined input.
    pub(crate) fn topic_prefixed(&self, prefix: &str, tail: &str) -> Option<u16> {
        self.topic_matching(|word| {
            word.get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix))
                && word
                    .get(prefix.len()..)
                    .and_then(|rest| rest.strip_prefix(' '))
                    .is_some_and(|rest| rest.eq_ignore_ascii_case(tail))
        })
    }

    fn topic_matching(&self, matches: impl Fn(&str) -> bool) -> Option<u16> {
        self.quotes
            .iter()
            .position(|q| {
                q.operations.iter().any(|op| {
                matches!(op, DialogueOp::Keywords(words) if words.iter().any(|w| matches(w)))
            })
            })
            .map(|i| i as u16)
    }
}

/// Which difficulty settings include this historical entry in the journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalVisibility {
    AllDifficulties,
    NoviceAndNormal,
    NoviceOnly,
    Hidden,
}

#[derive(Clone, Debug)]
pub struct FactDefinition {
    pub highlight_when_true: bool,
    pub visibility: JournalVisibility,
    pub id: FactId,
    pub symbol: String,
    pub description: String,
    pub alternate_description: String,
}
#[derive(Debug, Default)]
pub struct FactCatalog(pub Vec<FactDefinition>);
impl FactCatalog {
    pub fn get(&self, id: FactId) -> Option<&FactDefinition> {
        self.0.iter().find(|f| f.id == id)
    }
}
/// The definition of a fact the game has recorded.
impl std::ops::Index<FactId> for FactCatalog {
    type Output = FactDefinition;
    fn index(&self, id: FactId) -> &FactDefinition {
        self.get(id).expect("a fact the catalog defines")
    }
}
