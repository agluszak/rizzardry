//! The session owns history; these retained rows project it and localized strings.
use super::*;

/// What the NPC says as it hands over gold or an item, and as an item leaves
/// a member's pack or the party's items (retail `ProcessNpcQuoteEntry`,
/// `RemoveNpcScriptItem`), and the experience notice (`AwardPartyExperience`).
const QUEST_GOLD: usize = 0x7e9;
const QUEST_ITEM: usize = 0x7ea;
const ITEM_TAKEN_FROM: usize = 0x7ec;
const ITEM_TAKEN: usize = 0x7ed;
const QUEST_EXPERIENCE: usize = 0x232;
/// What an NPC says, in turn, to a question it has nothing to say to.
const NO_ANSWER: [usize; 2] = [1867, 1868];

pub(super) fn sync_transcript(
    views: ViewScope,
    mut commands: Commands,
    assets: Res<AssetServer>,
    strings: crate::presentation::screen_art::GameStrings,
    sessions: Query<Ref<Conversation>>,
    lists: Query<(Entity, Ref<Summary>, Option<&Children>)>,
    mut rows: Query<&mut BitmapText, With<TranscriptRow>>,
) {
    for (list, summary, children) in &lists {
        let c = sessions.get(views.session()).unwrap();
        if !summary.is_added() && !c.is_changed() && !strings.is_changed() {
            continue;
        }
        let lines = c
            .transcript
            .iter()
            .map(|line| match line {
                TranscriptLine::Npc(text) => (std::borrow::Cow::Borrowed(text.as_ref()), None),
                TranscriptLine::Told(outcome) => (
                    std::borrow::Cow::Owned(match outcome {
                        Outcome::Traded => "Trade complete.".into(),
                        Outcome::TradeRefused(error) => format!("Trade refused: {error:?}"),
                        Outcome::GiftRefused(error) => format!("Gift refused: {error:?}"),
                    }),
                    Some("retail://data/fonts/palettebronze.sti"),
                ),
                // Retail alternates its two answers for having nothing to say.
                TranscriptLine::NoAnswer { npc, second } => (
                    std::borrow::Cow::Owned(
                        strings.get(NO_ANSWER[usize::from(*second)]).replacen("%s", npc, 1),
                    ),
                    None,
                ),
                TranscriptLine::Question(text) => (
                    std::borrow::Cow::Borrowed(text.as_str()),
                    Some("retail://data/fonts/palettebronze.sti"),
                ),
                TranscriptLine::Reply(text) => (
                    std::borrow::Cow::Borrowed(text.as_str()),
                    Some("retail://data/fonts/palettegreen.sti"),
                ),
                // Retail shows gifts and removals in the NPC's own quote.
                TranscriptLine::Reward(QuestReward::Gold { giver, amount }) => (
                    std::borrow::Cow::Owned(
                        strings
                            .get(QUEST_GOLD)
                            .replacen("%s", giver, 1)
                            .replace("%d", &amount.to_string()),
                    ),
                    None,
                ),
                TranscriptLine::Reward(QuestReward::Item { name }) => {
                    (std::borrow::Cow::Owned(strings.get(QUEST_ITEM).replacen("%s", name, 1)), None)
                }
                TranscriptLine::Reward(QuestReward::Taken { member: Some(member) }) => (
                    std::borrow::Cow::Owned(strings.get(ITEM_TAKEN_FROM).replacen("%s", member, 1)),
                    None,
                ),
                TranscriptLine::Reward(QuestReward::Taken { member: None }) => {
                    (std::borrow::Cow::Borrowed(strings.get(ITEM_TAKEN)), None)
                }
                TranscriptLine::Reward(QuestReward::Experience { amount_each }) => (
                    std::borrow::Cow::Owned(
                        strings.get(QUEST_EXPERIENCE).replace("%d", &amount_each.to_string()),
                    ),
                    Some("retail://data/fonts/palettegreen.sti"),
                ),
            })
            // A recording without a line ("SOUND") shows nothing.
            .filter(|(text, _)| !text.is_empty());
        let old = children.map_or(&[][..], |children| &children[..]);
        let mut length = 0;
        let mut changed = false;
        let font = assets.load("retail://data/fonts/wiz_text_font.sti");
        let (mut green, mut bronze) = (None, None);
        for (index, (value, palette)) in lines.enumerate() {
            length = index + 1;
            let palette = palette.map(|path| {
                let cached = if path.ends_with("green.sti") { &mut green } else { &mut bronze };
                cached.get_or_insert_with(|| assets.load::<SpriteSheet>(path)).clone()
            });
            if let Some(entity) = old.get(index) {
                if let Ok(mut current) = rows.get_mut(*entity) {
                    if current.value != value {
                        current.value = value.into_owned();
                        changed = true;
                    }
                    if current.palette != palette {
                        current.palette = palette;
                        changed = true;
                    }
                }
            } else {
                commands.spawn((
                    TranscriptRow,
                    BitmapText {
                        font: font.clone(),
                        palette,
                        value: value.into_owned(),
                        width: 284.,
                        ..default()
                    },
                    BitmapWrap { width: 284, line_spacing: 0 },
                    Node { position_type: PositionType::Relative, flex_shrink: 0., ..default() },
                    ChildOf(list),
                ));
            }
        }
        for &entity in old.iter().skip(length) {
            commands.entity(entity).despawn();
        }
        if changed || old.len() != length {
            commands.entity(list).insert(ScrollToNewest);
        }
    }
}
pub(super) fn scroll_to_newest(
    mut commands: Commands,
    mut lists: Query<(Entity, &ComputedNode, &mut ScrollPosition), With<ScrollToNewest>>,
) {
    for (entity, node, mut scroll) in &mut lists {
        scroll.0.y = (node.content_size().y - node.size().y).max(0.) * node.inverse_scale_factor();
        commands.entity(entity).remove::<ScrollToNewest>();
    }
}
