use super::*;

pub(super) type MessageRow = (i64, MessageHit, Option<String>);

#[derive(Clone, Copy)]
pub(super) enum ExcerptSource<'a> {
    Marked(&'a [String]),
    Indexed(&'a [String]),
    Scanned(&'a [String]),
}

impl ExcerptSource<'_> {
    pub(super) fn excerpt(&self, content: &str) -> (String, Option<String>) {
        let tokens = match self {
            Self::Marked(short) => {
                let mut markers = content.match_indices('\x01').peekable();
                let first = markers.peek().map_or(0, |(offset, _)| *offset);
                if !short.is_empty() {
                    for (offset, marker) in markers {
                        let after = &content[offset + marker.len()..];
                        if let Some(anchor) = short.iter().find_map(|token| {
                            after
                                .get(..token.len())
                                .filter(|prefix| prefix.eq_ignore_ascii_case(token))
                        }) {
                            return (message_excerpt(content, offset), Some(anchor.to_owned()));
                        }
                    }
                }
                return (message_excerpt(content, first), None);
            }
            Self::Indexed(tokens) | Self::Scanned(tokens) => *tokens,
        };
        let unicode = matches!(self, Self::Scanned(_))
            && tokens.iter().any(|token| !token.chars().all(crate::utils::char_needs_trigram));
        let folded = unicode.then(|| content.to_lowercase());
        let text = folded.as_deref().unwrap_or(content);
        let first = tokens
            .iter()
            .filter_map(|token| {
                let exact = text.find(token);
                let upper = (!unicode && token.bytes().any(|b| b.is_ascii_lowercase()))
                    .then(|| text.find(&token.to_ascii_uppercase()))
                    .flatten();
                exact.into_iter().chain(upper).min().map(|offset| (offset, token))
            })
            .min_by_key(|(offset, token)| (*offset, std::cmp::Reverse(token.len())));
        let Some((offset, token)) = first else {
            return (message_excerpt(content, 0), None);
        };
        let range = if unicode {
            let mut positions = content
                .char_indices()
                .flat_map(|(i, c)| c.to_lowercase().map(move |_| i..i + c.len_utf8()));
            let Some(first) = positions.nth(text[..offset].chars().count()) else {
                return (message_excerpt(content, 0), None);
            };
            let last = positions.take(token.chars().count() - 1).last();
            first.start..last.unwrap_or(first).end
        } else {
            offset..offset + token.len()
        };
        (message_excerpt(content, range.start), Some(content[range].to_owned()))
    }
}

pub(super) fn select_hits(
    rows: Vec<MessageRow>,
    per_session_limit: Option<u32>,
    limit: usize,
) -> (Vec<MessageHit>, Vec<Option<String>>) {
    let mut counts: HashMap<String, u32> = HashMap::new();
    let mut anchors = Vec::new();
    let mut final_hits = Vec::with_capacity(limit);
    for (_, hit, anchor) in rows {
        if let Some(cap) = per_session_limit {
            let seen = counts.entry(hit.session_id.clone()).or_default();
            if *seen >= cap {
                continue;
            }
            *seen += 1;
        }
        anchors.push(anchor);
        final_hits.push(hit);
        if final_hits.len() == limit {
            break;
        }
    }
    (final_hits, anchors)
}
