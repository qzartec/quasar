use quick_xml::{events::Event, Reader, Writer};

const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug)]
pub struct FormatError {
    phrase: Option<&'static str>,
    source: Option<anyhow::Error>,
}

impl FormatError {
    fn phrase(phrase: &'static str) -> Self {
        Self {
            phrase: Some(phrase),
            source: None,
        }
    }
    fn contextual(phrase: &'static str, source: impl Into<anyhow::Error>) -> Self {
        Self {
            phrase: Some(phrase),
            source: Some(source.into()),
        }
    }
    fn external(source: impl Into<anyhow::Error>) -> Self {
        Self {
            phrase: None,
            source: Some(source.into()),
        }
    }
    pub fn display(&self) -> String {
        match (self.phrase, &self.source) {
            (Some(phrase), Some(source)) => format!("{}: {source:#}", crate::i18n::text(phrase)),
            (Some(phrase), None) => crate::i18n::text(phrase).to_owned(),
            (None, Some(source)) => format!("{source:#}"),
            (None, None) => String::new(),
        }
    }
}

pub fn json(text: &str) -> Result<String, FormatError> {
    if text.len() > MAX_BYTES {
        return Err(FormatError::phrase("msg.da56d978da51e262"));
    }
    let _: serde_json::Value = serde_json::from_str(text)
        .map_err(|error| FormatError::contextual("msg.68e982eec06eaf6f", error))?;
    let mut output = String::new();
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    let tokens: Vec<char> = text.chars().collect();
    for (index, &ch) in tokens.iter().enumerate() {
        if quoted {
            output.push(ch);
            if output.len() + 1 > MAX_BYTES {
                return Err(FormatError::phrase("msg.da56d978da51e262"));
            }
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
            continue;
        }
        match ch {
            '"' => {
                quoted = true;
                output.push(ch);
            }
            '{' | '[' => {
                output.push(ch);
                depth += 1;
                if tokens[index + 1..]
                    .iter()
                    .find(|c| !c.is_whitespace())
                    .is_some_and(|c| *c != '}' && *c != ']')
                {
                    output.push('\n');
                    output.push_str(&"  ".repeat(depth));
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                if !output.ends_with('{') && !output.ends_with('[') {
                    output.push('\n');
                    output.push_str(&"  ".repeat(depth));
                }
                output.push(ch);
            }
            ',' => {
                output.push_str(",\n");
                output.push_str(&"  ".repeat(depth));
            }
            ':' => output.push_str(": "),
            ch if ch.is_whitespace() => {}
            ch => output.push(ch),
        }
        if output.len() + 1 > MAX_BYTES {
            return Err(FormatError::phrase("msg.da56d978da51e262"));
        }
    }
    if output.len() + 1 > MAX_BYTES {
        return Err(FormatError::phrase("msg.da56d978da51e262"));
    }
    output.push('\n');
    Ok(output)
}

pub fn xml(text: &str) -> Result<String, FormatError> {
    if text.len() > MAX_BYTES {
        return Err(FormatError::phrase("msg.da56d978da51e262"));
    }
    let mut reader = Reader::from_str(text);
    reader.config_mut().check_end_names = true;
    let mut events = Vec::new();
    let mut xml_space_flags = Vec::new();
    let mut depth = 0usize;
    let mut roots = 0usize;
    // (start_index, has_text, has_child_node, has_whitespace_text, preserve_space)
    let mut stack: Vec<(usize, bool, bool, bool, bool)> = Vec::new();
    let mut protected = Vec::<std::ops::Range<usize>>::new();
    loop {
        let event = reader
            .read_event()
            .map_err(|error| FormatError::contextual("msg.0a9e404b37e1405b", error))?;
        let mut event_xml_space = stack.last().is_some_and(|n| n.4);
        match &event {
            Event::DocType(_) => return Err(FormatError::phrase("msg.632d05673d7ff735")),
            Event::Start(start) | Event::Empty(start) => {
                if depth == 0 {
                    roots += 1;
                }
                let mut preserve_space = event_xml_space;
                if let Some(parent) = stack.last_mut() {
                    parent.2 = true;
                }
                for attribute in start.attributes() {
                    let attribute = attribute
                        .map_err(|error| FormatError::contextual("msg.dc31394841107007", error))?;
                    if attribute.key.as_ref() == b"xml:space" {
                        if attribute.value.as_ref() == b"preserve" {
                            preserve_space = true;
                        } else if attribute.value.as_ref() == b"default" {
                            preserve_space = false;
                        }
                    }
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                    stack.push((events.len(), false, false, false, preserve_space));
                }
            }
            Event::End(_) => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| FormatError::phrase("msg.e1934b3dcd2b2a69"))?;
                let (start, has_text, has_child_node, has_whitespace_text, preserve) = stack
                    .pop()
                    .ok_or_else(|| FormatError::phrase("msg.e1934b3dcd2b2a69"))?;
                event_xml_space = preserve;
                if (has_text && has_child_node) || (!has_child_node && has_whitespace_text) {
                    protected.push((start + 1)..(events.len() + 1));
                }
            }
            Event::Text(value) => {
                let value = value.decode().map_err(FormatError::external)?;
                if !value.trim().is_empty() {
                    if depth == 0 {
                        return Err(FormatError::phrase("msg.8293a6448cc830ef"));
                    }
                    if let Some(parent) = stack.last_mut() {
                        parent.1 = true;
                    }
                } else if !value.is_empty() {
                    if let Some(parent) = stack.last_mut() {
                        parent.3 = true;
                    }
                }
            }
            Event::CData(_) | Event::GeneralRef(_) => {
                if let Some(parent) = stack.last_mut() {
                    parent.1 = true;
                }
            }
            Event::Comment(_) | Event::PI(_) => {
                if let Some(parent) = stack.last_mut() {
                    parent.2 = true;
                }
            }
            Event::Eof => break,
            _ => {}
        }
        events.push(event.into_owned());
        xml_space_flags.push(event_xml_space);
    }
    if roots != 1 || depth != 0 {
        return Err(FormatError::phrase("msg.8046ce1dc94d1095"));
    }
    for event in xml::reader::EventReader::from_str(text) {
        event.map_err(|error| FormatError::contextual("msg.0a9e404b37e1405b", error))?;
    }
    protected.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| b.end.cmp(&a.end)));
    let mut outer = Vec::<std::ops::Range<usize>>::new();
    for range in protected {
        if outer.last().is_none_or(|last| range.start >= last.end) {
            outer.push(range);
        }
    }
    let protected = outer;
    let mut protected_index = 0;
    let mut writer = Writer::new(Vec::new());
    depth = 0;
    let mut previous_was_text = false;
    let mut previous_was_start = false;
    for (index, event) in events.into_iter().enumerate() {
        while protected
            .get(protected_index)
            .is_some_and(|range| range.end <= index)
        {
            protected_index += 1;
        }
        let protected_range = protected.get(protected_index);
        let preserve =
            xml_space_flags[index] || protected_range.is_some_and(|range| range.contains(&index));
        if !preserve && matches!(&event, Event::Text(t) if t.iter().all(u8::is_ascii_whitespace)) {
            continue;
        }
        if matches!(&event, Event::End(_)) {
            depth = depth.saturating_sub(1);
        }
        let is_text = matches!(
            &event,
            Event::Text(_) | Event::CData(_) | Event::GeneralRef(_)
        );
        let end_after_text = matches!(&event, Event::End(_)) && previous_was_text;
        let end_after_start = matches!(&event, Event::End(_)) && previous_was_start;
        if !preserve && !is_text && !end_after_text && !end_after_start && !writer.get_ref().is_empty() {
            writer.get_mut().extend_from_slice(b"\n");
            writer
                .get_mut()
                .extend_from_slice("  ".repeat(depth).as_bytes());
        }
        writer
            .write_event(event.borrow())
            .map_err(FormatError::external)?;
        if writer.get_ref().len() + 1 > MAX_BYTES {
            return Err(FormatError::phrase("msg.da56d978da51e262"));
        }
        if matches!(&event, Event::Start(_)) {
            depth += 1;
            previous_was_start = true;
        } else {
            previous_was_start = false;
        }
        previous_was_text = is_text;
    }
    if writer.get_ref().len() + 1 > MAX_BYTES {
        return Err(FormatError::phrase("msg.da56d978da51e262"));
    }
    Ok(String::from_utf8(writer.into_inner()).map_err(FormatError::external)? + "\n")
}


