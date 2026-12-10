//! Dispatcher URL values: host, region id, channel prefix and query version.
//!
//! The template itself comes from the unwrapped metadata; this module holds
//! only the per-biz constants, the single-pass encoded expansion of the
//! template, and the rewrite used to force the selected host into a template
//! that pins a different one.
//! After formatting, the built URL is checked exactly — `https` scheme, the
//! pinned host with no port or user info, the exact path, no fragment, and
//! precisely the expected parameter set once each (the per-biz constants plus
//! the caller's version and seed) — so a template change is a loud error
//! rather than a silent request to the wrong channel.

use crate::{DispatchError, Result};
use girpr_model::Region;
use girpr_request_url::encode_value;

/// The global template from `metadata_summary.json`.
const GLOBAL_TEMPLATE: &str = "https://{0}.yuanshen.com/query_cur_region?version={1}&lang=1&platform=3&binary=1\
     &time=260&channel_id=1&sub_channel_id=1&account_type=1&dispatchSeed={2}&key_id=5";
/// The CN template recorded in full; used by the offline tests as a
/// fail-closed default when a template is missing.
const CN_TEMPLATE: &str = "https://cngfdispatch.yuanshen.com/query_cur_region?version={1}&lang=2&platform=3&binary=1\
     &time=561&channel_id=1&sub_channel_id=1&account_type=1&dispatchSeed={2}&key_id=4";
/// The Bilibili template recorded in full, likewise.
const BILIBILI_TEMPLATE: &str = "https://cnqddispatch.yuanshen.com/query_cur_region?version={1}&lang=2&platform=3&binary=1\
     &time=561&channel_id=14&sub_channel_id=0&account_type=0&dispatchSeed={2}&key_id=4";

/// The per-region template table, in [`template_for`]'s terms.
pub const DEFAULT_URL_TEMPLATES: [(Region, &str); 3] = [
    (Region::Hk4eGlobal, GLOBAL_TEMPLATE),
    (Region::Hk4eCn, CN_TEMPLATE),
    (Region::Hk4eBilibili, BILIBILI_TEMPLATE),
];

/// Collapse parity (pinned checkout): `PresetConfig.GetRegServerNameID` in
/// `reference-projects/Collapse/CollapseLauncher/Classes/Helper/Metadata/PresetConfig.cs`
/// and `DispatchHelper.GetSubdomainByRegionID` in
/// `reference-projects/Collapse/Hi3Helper.EncTool/Parser/YSDispatchHelper/DispatchHelper.cs`
/// (`rg -n 'GetRegServerNameID|GetSubdomainByRegionID' reference-projects/Collapse`):
/// global's region id is the registry default (USA = 0), CN is 4 and Bilibili is 5.
pub const fn region_id(biz: Region) -> u8 {
    match biz {
        Region::Hk4eGlobal => 0,
        Region::Hk4eCn => 4,
        Region::Hk4eBilibili => 5,
    }
}

/// Collapse parity (pinned checkout): the `regionID >= 4` branch of the
/// `DispatchHelper` constructor in
/// `reference-projects/Collapse/Hi3Helper.EncTool/Parser/YSDispatchHelper/DispatchHelper.cs`
/// (`rg -n 'CNRELWin|GetSubdomainByRegionID' reference-projects/Collapse/Hi3Helper.EncTool/Parser/YSDispatchHelper/DispatchHelper.cs`):
/// `CNRELWin` from region 4 upward.
pub const fn channel_prefix(biz: Region) -> &'static str {
    match biz {
        Region::Hk4eGlobal => "OSRELWin",
        Region::Hk4eCn | Region::Hk4eBilibili => "CNRELWin",
    }
}

/// The host pinned by each per-biz `GameDispatchURL` in the metadata.
pub const fn dispatch_host(biz: Region) -> &'static str {
    match biz {
        Region::Hk4eGlobal => "osusadispatch",
        Region::Hk4eCn => "cngfdispatch",
        Region::Hk4eBilibili => "cnqddispatch",
    }
}

/// `(ChannelID, SubChannelID)` from the preset; global has no fixed tuple, so
/// `(1, 0)` records its registry-default channel.
pub const fn preset_channel_tuple(biz: Region) -> (u8, u8) {
    match biz {
        Region::Hk4eGlobal => (1, 0),
        Region::Hk4eCn => (1, 1),
        Region::Hk4eBilibili => (14, 0),
    }
}

pub const fn channel_id(biz: Region) -> u8 {
    preset_channel_tuple(biz).0
}

pub const fn sub_channel_id(biz: Region) -> u8 {
    preset_channel_tuple(biz).1
}

pub const fn account_type(biz: Region) -> u8 {
    // Bili is the only channel that uses account type 0.
    match biz {
        Region::Hk4eBilibili => 0,
        Region::Hk4eGlobal | Region::Hk4eCn => 1,
    }
}

/// The `(channel_id, sub_channel_id, account_type)` that actually appear in
/// the query string. The global template pins `sub_channel_id=1` even though
/// its preset `SubChannelID` is 0 — they are different fields and must not be
/// conflated when validating the recorded URL.
pub const fn query_channel_tuple(biz: Region) -> (u8, u8, u8) {
    match biz {
        Region::Hk4eGlobal | Region::Hk4eCn => (1, 1, 1),
        Region::Hk4eBilibili => (14, 0, 0),
    }
}

/// The dispatcher query version is the channel prefix plus `meta.latest` —
/// e.g. `OSRELWin7.2.0`, never the pre-repair local version.
pub fn query_version(biz: Region, latest: &str) -> String {
    format!("{}{}", channel_prefix(biz), latest)
}

/// Expand the metadata template in a single pass: `{0}` is the host, `{1}`
/// the version and `{2}` the seed. The substituted values are percent-encoded
/// with the shared query-value table before they are spliced in, and the scan
/// never re-reads a value it has just written, so a value carrying `{0}`/
/// `{1}`/`{2}`, `&`, `=` or `#` stays one inert value instead of stealing a
/// later placeholder or injecting parameters. Legitimate versions and seeds
/// are unreserved tokens, so they pass through the encoding unchanged. A
/// template that pins a different authority is rewritten to the selected
/// host.
pub fn build_dispatcher_url(
    template: &str,
    host: &str,
    version: &str,
    seed: &str,
) -> Result<String> {
    // The host is a subdomain label sequence (optionally dotted), never a
    // free-form authority fragment: delimiters in it would be spliced into
    // the template before `Url` forcing below could reject them.
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(DispatchError::Metadata(format!(
            "invalid dispatcher host: {host:?}"
        )));
    }
    // CN/Bili templates pin the host outright (no `{0}`); global uses the
    // placeholder. Both are accepted, and both are rewritten to the selected
    // host below so a mismatched template cannot send the query elsewhere.
    let host_placeholders = template.matches("{0}").count();
    if host_placeholders > 1
        || template.matches("{1}").count() != 1
        || template.matches("{2}").count() != 1
    {
        return Err(DispatchError::Metadata(format!(
            "dispatcher URL template must carry {{1}} and {{2}} once and at most one {{0}}: {template:?}"
        )));
    }
    let expanded = expand_template(template, host, version, seed)?;
    let mut url = url::Url::parse(&expanded).map_err(|e| {
        DispatchError::Metadata(format!("dispatcher URL is not absolute: {expanded:?}: {e}"))
    })?;
    // Force the authority unconditionally: a template that pins a different
    // host, a port or user info must not redirect the query. This is the same
    // fail-closed rewrite the string version made, now owned by `Url`.
    url.set_host(Some(&format!("{host}.yuanshen.com")))
        .map_err(|_| DispatchError::Metadata(format!("invalid dispatcher host: {host:?}")))?;
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_port(None)
        .map_err(|_| DispatchError::Metadata(format!("invalid dispatcher port: {expanded:?}")))?;
    Ok(url.to_string())
}

/// Single-pass template expansion. The placeholder counts in the template are
/// checked by the caller; this scan additionally rejects any other brace in
/// the template, so a changed template cannot smuggle a half-substituted
/// placeholder past the count check.
fn expand_template(template: &str, host: &str, version: &str, seed: &str) -> Result<String> {
    let values = [
        encode_value(host),
        encode_value(version),
        encode_value(seed),
    ];
    let placeholders = ["{0}", "{1}", "{2}"];
    let mut expanded =
        String::with_capacity(template.len() + values[0].len() + values[1].len() + values[2].len());
    let mut rest = template;
    loop {
        let Some(open) = rest.find('{') else {
            if rest.contains('}') {
                return Err(stray_brace(template));
            }
            expanded.push_str(rest);
            return Ok(expanded);
        };
        let literal = &rest[..open];
        if literal.contains('}') {
            return Err(stray_brace(template));
        }
        expanded.push_str(literal);
        let tail = &rest[open..];
        let Some(index) = placeholders
            .iter()
            .position(|placeholder| tail.starts_with(placeholder))
        else {
            return Err(stray_brace(template));
        };
        expanded.push_str(&values[index]);
        rest = &tail[placeholders[index].len()..];
    }
}

fn stray_brace(template: &str) -> DispatchError {
    DispatchError::Metadata(format!(
        "dispatcher URL template carries a stray brace outside {{0}}, {{1}} and {{2}}: {template:?}"
    ))
}

/// Check a built dispatcher URL exactly: `https` scheme, the pinned host for
/// `biz` with no port or user info, the exact path, no fragment, and precisely
/// the expected query parameters once each — the fixed per-biz constants plus
/// the `version` and `seed` the caller substituted (compared after percent
/// decoding, so an encoded value matches the value that was encoded). Called
/// by the query path so a template from a changed metadata blob cannot
/// silently switch `key_id` or `lang`, move a parameter into the fragment, or
/// add, drop or duplicate parameters.
pub fn validate_dispatcher_url(url: &str, biz: Region, version: &str, seed: &str) -> Result<()> {
    if version.is_empty() || seed.is_empty() {
        return Err(DispatchError::Metadata(
            "dispatcher URL expected version and seed must not be empty".into(),
        ));
    }
    let lang = if biz == Region::Hk4eGlobal { 1 } else { 2 };
    let time = if biz == Region::Hk4eGlobal { 260 } else { 561 };
    let key_id = if biz == Region::Hk4eGlobal { 5 } else { 4 };
    let (query_channel, query_sub_channel, query_account_type) = query_channel_tuple(biz);
    let expected: Vec<(&str, String)> = vec![
        ("version", version.to_owned()),
        ("lang", lang.to_string()),
        ("platform", "3".to_owned()),
        ("binary", "1".to_owned()),
        ("time", time.to_string()),
        ("channel_id", query_channel.to_string()),
        ("sub_channel_id", query_sub_channel.to_string()),
        ("account_type", query_account_type.to_string()),
        ("dispatchSeed", seed.to_owned()),
        ("key_id", key_id.to_string()),
    ];
    let parsed = url::Url::parse(url).map_err(|e| {
        DispatchError::Metadata(format!("dispatcher URL is not absolute: {url:?}: {e}"))
    })?;
    if parsed.scheme() != "https" {
        return Err(DispatchError::Metadata(format!(
            "dispatcher URL for {biz} is not https: {url:?}"
        )));
    }
    let expected_host = format!("{}.yuanshen.com", dispatch_host(biz));
    if parsed.host_str() != Some(expected_host.as_str()) {
        return Err(DispatchError::Metadata(format!(
            "dispatcher URL for {biz} has host {:?}, expected {expected_host:?}: {url:?}",
            parsed.host_str()
        )));
    }
    // `Url` normalization drops an explicit default port and empty user
    // info, so the raw authority is checked as well: the pinned host alone
    // may stand there, with no `@` and no `:`.
    let authority_extras = url.split("://").nth(1).is_some_and(|after_scheme| {
        let end = after_scheme
            .find(['/', '?', '#', '\\'])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..end];
        authority.contains('@') || authority.contains(':')
    });
    if authority_extras
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(DispatchError::Metadata(format!(
            "dispatcher URL for {biz} carries a port or user info: {url:?}"
        )));
    }
    if parsed.path() != "/query_cur_region" {
        return Err(DispatchError::Metadata(format!(
            "dispatcher URL for {biz} has path {:?}, expected \"/query_cur_region\": {url:?}",
            parsed.path()
        )));
    }
    if parsed.fragment().is_some() {
        return Err(DispatchError::Metadata(format!(
            "dispatcher URL for {biz} carries a fragment: {url:?}"
        )));
    }
    let sent: Vec<_> = parsed.query_pairs().collect();
    for (key, _) in &sent {
        if !expected.iter().any(|(k, _)| *k == key.as_ref()) {
            return Err(DispatchError::Metadata(format!(
                "dispatcher URL for {biz} has unexpected query parameter {key:?}: {url:?}"
            )));
        }
    }
    for (key, value) in &expected {
        let count = sent
            .iter()
            .filter(|(k, v)| k.as_ref() == *key && v.as_ref() == value.as_str())
            .count();
        if count == 0 {
            return Err(DispatchError::Metadata(format!(
                "dispatcher URL for {biz} is missing {key}={value:?}: {url:?}"
            )));
        }
        if count > 1 {
            return Err(DispatchError::Metadata(format!(
                "dispatcher URL for {biz} repeats {key}={value:?}: {url:?}"
            )));
        }
    }
    if sent.len() != expected.len() {
        return Err(DispatchError::Metadata(format!(
            "dispatcher URL for {biz} has {} query parameters, expected {}: {url:?}",
            sent.len(),
            expected.len()
        )));
    }
    Ok(())
}

/// The recorded default template for `biz`.
///
/// An exhaustive match, not a table lookup with a fallback: a future
/// `Region` variant fails to compile here until its template is recorded,
/// instead of silently reusing the global template for a region it does
/// not describe.
pub fn template_for(biz: Region) -> &'static str {
    match biz {
        Region::Hk4eGlobal => GLOBAL_TEMPLATE,
        Region::Hk4eCn => CN_TEMPLATE,
        Region::Hk4eBilibili => BILIBILI_TEMPLATE,
    }
}
