//! Bounded queue payloads. Browser metadata is only encoded inside a sealed V4 record.
use super::*;

pub(super) fn encode(next: &[Scheduled], protected: bool) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    out.write_all(if protected { V4 } else { V3 }.as_bytes())?;
    for record in next {
        let category = record.category.map_or(Category::ALL.len(), Category::index);
        let name_bytes = record.name_probe.as_ref().and_then(Option::as_deref);
        let name_len = record.name_probe.as_ref().map_or_else(
            || "-".to_owned(),
            |_| name_bytes.map_or(0, str::len).to_string(),
        );
        let browser = record.browser.as_ref();
        let filename = browser.map_or("", |source| &source.filename);
        let origin = browser
            .and_then(|source| source.origin.as_deref())
            .unwrap_or("");
        let lengths = if protected {
            format!(" {} {}", filename.len(), origin.len())
        } else {
            String::new()
        };
        writeln!(
            out,
            "{} {} {category} {} {} {} {} {} {name_len} {}{lengths}",
            record.id,
            record.when,
            u8::from(record.configured_destination),
            u8::from(record.launched),
            record.url.len(),
            record.destination.len(),
            record.description.len(),
            recurrence_code(record.recurrence)
        )?;
        out.write_all(record.url.as_bytes())?;
        out.write_all(record.destination.as_bytes())?;
        out.write_all(record.description.as_bytes())?;
        if let Some(name) = name_bytes {
            out.write_all(name.as_bytes())?;
        }
        out.write_all(filename.as_bytes())?;
        out.write_all(origin.as_bytes())?;
        out.write_all(b"\n")?;
    }
    Ok(out)
}

pub(super) fn decode(text: &str, protected: bool) -> Option<Vec<Scheduled>> {
    let (mut rest, version) = if protected {
        (text.strip_prefix(V4)?, 4)
    } else if let Some(rest) = text.strip_prefix(V3) {
        (rest, 3)
    } else if let Some(rest) = text.strip_prefix(V2) {
        (rest, 2)
    } else {
        (text.strip_prefix(V1)?, 1)
    };
    let mut queue = Vec::new();
    while !rest.is_empty() {
        if queue.len() == MAX_SCHEDULED {
            return None;
        }
        let (header, payload) = rest.split_once('\n')?;
        if header.len() > MAX_HEADER {
            return None;
        }
        let mut fields = header.split(' ');
        let id = fields.next()?.parse().ok()?;
        let when = fields.next()?.parse().ok()?;
        let category = match fields.next()?.parse::<usize>().ok()? {
            index if index == Category::ALL.len() => None,
            index => Some(*Category::ALL.get(index)?),
        };
        let configured_destination = flag(fields.next()?)?;
        let launched = flag(fields.next()?)?;
        let (url, payload) = take_field(payload, fields.next()?, MAX_URL)?;
        let (destination, payload) = take_field(payload, fields.next()?, MAX_PATH)?;
        let (description, tail) = take_field(payload, fields.next()?, MAX_DESCRIPTION_BYTES)?;
        let (name_probe, tail) = if version >= 2 {
            match fields.next()? {
                "-" => (None, tail),
                "0" => (Some(None), tail),
                length => {
                    let length = length.parse::<usize>().ok()?;
                    if !(1..=MAX_BASENAME).contains(&length) {
                        return None;
                    }
                    let (name, tail) = tail.split_at_checked(length)?;
                    (Some(Some(name.to_owned())), tail)
                }
            }
        } else {
            (None, tail)
        };
        let recurrence = if version >= 3 {
            parse_recurrence(fields.next()?)?
        } else {
            Recurrence::Once
        };
        let (browser, tail) = if protected {
            let (filename, tail) = take_field(tail, fields.next()?, MAX_BASENAME)?;
            let (origin, tail) = take_field(tail, fields.next()?, MAX_ORIGIN)?;
            if filename.is_empty() && !origin.is_empty() {
                return None;
            }
            (
                (!filename.is_empty()).then(|| BrowserSource {
                    filename: filename.to_owned(),
                    origin: (!origin.is_empty()).then(|| origin.to_owned()),
                }),
                tail,
            )
        } else {
            (None, tail)
        };
        if fields.next().is_some() {
            return None;
        }
        rest = tail.strip_prefix('\n')?;
        queue.push(Scheduled {
            id,
            when,
            recurrence,
            url: url.into(),
            destination: destination.into(),
            description: description.into(),
            category,
            configured_destination,
            launched,
            name_probe,
            browser,
        });
    }
    valid(&queue).then_some(queue)
}

pub(super) fn take_field<'a>(
    payload: &'a str,
    length: &str,
    max: usize,
) -> Option<(&'a str, &'a str)> {
    let length = length.parse::<usize>().ok()?;
    (length <= max)
        .then(|| payload.split_at_checked(length))
        .flatten()
}

fn recurrence_code(recurrence: Recurrence) -> &'static str {
    match recurrence {
        Recurrence::Once => "0",
        Recurrence::Daily => "1",
        Recurrence::Weekly => "2",
    }
}

fn parse_recurrence(value: &str) -> Option<Recurrence> {
    match value {
        "0" => Some(Recurrence::Once),
        "1" => Some(Recurrence::Daily),
        "2" => Some(Recurrence::Weekly),
        _ => None,
    }
}

fn flag(value: &str) -> Option<bool> {
    match value {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}
