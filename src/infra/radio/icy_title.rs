use encoding_rs::Encoding;

pub(super) fn charset_from_content_type(content_type: &str) -> Option<String> {
  let mut quoted = false;
  let mut escaped = false;
  let parameters = content_type.split(|ch| {
    if std::mem::take(&mut escaped) {
      return false;
    }
    match ch {
      '"' => quoted = !quoted,
      '\\' if quoted => escaped = true,
      ';' if !quoted => return true,
      _ => {}
    }
    false
  });
  parameters.skip(1).find_map(|parameter| {
    let (key, value) = parameter.split_once('=').unwrap_or((parameter, ""));
    key.trim().eq_ignore_ascii_case("charset").then(|| {
      let value = value.trim();
      // Keep malformed declarations as unknown labels, so they cannot enable guessing.
      unquote_charset(value).unwrap_or_else(|| value.to_owned())
    })
  })
}

fn unquote_charset(value: &str) -> Option<String> {
  let mut chars = value.strip_prefix('"')?.chars();
  let mut label = String::new();
  while let Some(ch) = chars.next() {
    match ch {
      '"' if chars.as_str().is_empty() => return Some(label),
      '"' => return None,
      '\\' => label.push(chars.next()?),
      _ => label.push(ch),
    }
  }
  None
}

pub(super) fn decode_legacy_title(bytes: &[u8], charset: Option<&str>) -> Option<String> {
  let encoding = if let Some(charset) = charset {
    Encoding::for_label(charset.as_bytes())?
  } else {
    // Big5, GBK and Shift_JIS can use ASCII bytes as multibyte trail bytes.
    // Adjacent high bytes can also be multibyte text or broken UTF-8.
    if bytes.windows(2).any(|pair| {
      matches!(
        pair,
        [0x80..=0xff, 0x80..=0xff] | [0x81..=0xfe, b'@'..=b'~']
      )
    }) {
      return None;
    }
    encoding_rs::WINDOWS_1252
  };
  let text = encoding.decode_without_bom_handling_and_without_replacement(bytes)?;
  legacy_stream_title(text.trim_end_matches('\0')).map(str::to_owned)
}

fn legacy_stream_title(mut fields: &str) -> Option<&str> {
  loop {
    let (key, value) =
      split_icy_field(fields.trim_start_matches(|ch: char| ch == ';' || ch.is_whitespace()))?;
    let is_title = key.eq_ignore_ascii_case("StreamTitle");
    if let Some(quoted) = value.strip_prefix('\'') {
      let (value, rest) = split_icy_quoted_value(quoted)?;
      if is_title {
        return Some(value);
      }
      fields = rest;
    } else if is_title {
      return None;
    } else {
      fields = value.split_once(';')?.1;
    }
  }
}

fn split_icy_field(field: &str) -> Option<(&str, &str)> {
  let (key, value) = field.split_once('=')?;
  let key = key.trim();
  if key.is_empty()
    || !key
      .bytes()
      .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
  {
    return None;
  }
  Some((key, value.trim_start()))
}

fn split_icy_quoted_value(quoted: &str) -> Option<(&str, &str)> {
  for (index, _) in quoted.match_indices(';') {
    let rest = &quoted[index + 1..];
    if let Some(value) = quoted[..index].trim_end().strip_suffix('\'') {
      return Some((value, rest));
    }
    // Semicolons can occur within a title, but a new quoted field cannot close it.
    let next = rest.split(';').next().unwrap_or_default();
    if split_icy_field(next).is_some_and(|(_, value)| value.starts_with('\'')) {
      return None;
    }
  }
  Some((quoted.trim_end().strip_suffix('\'')?, ""))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn legacy_metadata_only_recovers_blocks_with_a_title() {
    assert!(decode_legacy_title(b"StreamUrl='caf\xe9';", None).is_none());
    for (bytes, charset, expected) in [
      (&b"StreamTitle='Beyonc\xe9';\0\0"[..], None, "Beyoncé"),
      (b"StreamTitle='\xb8\xe8\xc7\xfa';", Some("GBK"), "歌曲"),
      (b"StreamTitle='';StreamUrl='caf\xe9';", None, ""),
      (
        b"StreamUrl=''; sTrEaMtItLe = 'D'Angelo; Caf\xe9' ;",
        None,
        "D'Angelo; Café",
      ),
    ] {
      assert_eq!(
        decode_legacy_title(bytes, charset).as_deref(),
        Some(expected)
      );
    }
    assert!(decode_legacy_title(b"StreamTitle='\xb8\xe8\xc7\xfa';", None).is_none());
    for charset in ["UTF-8", "unknown"] {
      assert!(decode_legacy_title(b"StreamTitle='Beyonc\xe9';", Some(charset)).is_none());
    }
  }
}
