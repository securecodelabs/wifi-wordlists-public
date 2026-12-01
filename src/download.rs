use crate::{
    catalog::{Wordlist, validate_url},
    engine::{Control, hash_file},
    storage::{Library, Paths, Receipt, write_json},
};
use anyhow::{Context, Result, ensure};
use reqwest::{StatusCode, header};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    future::Future,
    io::Write,
    time::Duration,
};

async fn cancellable_http<T>(
    future: impl Future<Output = std::result::Result<T, reqwest::Error>>,
    control: &Control,
    context: &str,
) -> Result<T> {
    // Keep polling the SAME request; timing out the borrowed pinned future does
    // not restart it. Cancellation drops it, including any in-flight redirect.
    let mut future = std::pin::pin!(future);
    loop {
        control.check()?;
        if let Ok(result) = tokio::time::timeout(Duration::from_millis(100), future.as_mut()).await
        {
            return result.with_context(|| context.to_owned());
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Resume {
    url: String,
    validator: String,
    total: Option<u64>,
    #[serde(default)]
    response_date: Option<String>,
}

fn header_text(headers: &header::HeaderMap, name: header::HeaderName) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

fn strong_etag(value: &str) -> bool {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .is_some_and(|v| v.bytes().all(|b| b == 0x21 || (0x23..=0x7e).contains(&b)))
}

fn strong_date(modified: &str, response_date: Option<&str>) -> bool {
    let Some(date) = response_date.and_then(|v| httpdate::parse_http_date(v).ok()) else {
        return false;
    };
    let Ok(modified) = httpdate::parse_http_date(modified) else {
        return false;
    };
    // RFC 9110 permits date validators when their age establishes strength.
    // Use a conservative 60-second margin for possible clock differences.
    date.duration_since(modified)
        .is_ok_and(|age| age >= Duration::from_secs(60))
}

fn response_validator(headers: &header::HeaderMap) -> (String, Option<String>) {
    if headers.contains_key(header::ETAG) {
        // A weak/malformed ETag must not be replaced with a date validator.
        return (
            header_text(headers, header::ETAG)
                .filter(|v| strong_etag(v))
                .unwrap_or_default(),
            None,
        );
    }
    let date = header_text(headers, header::DATE);
    if let Some(modified) = header_text(headers, header::LAST_MODIFIED)
        && strong_date(&modified, date.as_deref())
    {
        return (modified, date);
    }
    (String::new(), None)
}

fn verify_partial(
    library: &Library,
    paths: &Paths,
    entry: &Wordlist,
    url: &str,
    control: &Control,
) -> Result<Receipt> {
    let result = hash_file(&paths.partial, entry, url, control);
    // Keep resumable bytes after cancellation, but a failed integrity check must
    // force a fresh request next time instead of repeatedly hashing corrupt data.
    if result.is_err() && control.check().is_ok() {
        library
            .remove(&paths.resume)
            .context("Cannot invalidate failed download resume metadata")?;
    }
    result
}

pub fn parse_range(value: &str) -> Result<(u64, u64, u64)> {
    let (range, total) = value
        .strip_prefix("bytes ")
        .context("Invalid Content-Range unit")?
        .split_once('/')
        .context("Missing range total")?;
    let (start, end) = range.split_once('-').context("Missing range end")?;
    let (start, end, total) = (
        start.parse::<u64>()?,
        end.parse::<u64>()?,
        total.parse::<u64>()?,
    );
    ensure!(start <= end && end < total, "Invalid Content-Range bounds");
    Ok((start, end, total))
}

pub async fn download(library: &Library, entry: &Wordlist, control: &Control) -> Result<()> {
    let url = entry.url.as_deref().context("This collection has no direct HTTP URL. Open Source and Import an individual archive, or configure a direct URL.")?;
    validate_url(url)?;
    let p = library.paths(entry)?;
    ensure!(
        !p.archive.exists(),
        "Archive already exists; use Verify or Unpack"
    );
    let old: Option<Resume> = if p.resume.is_file() && fs::metadata(&p.resume)?.len() < 65536 {
        serde_json::from_slice(&fs::read(&p.resume)?).ok()
    } else {
        None
    };
    let partial_size = match fs::metadata(&p.partial) {
        Ok(metadata) => {
            ensure!(
                metadata.is_file(),
                "Partial download must be a regular file"
            );
            metadata.len()
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => return Err(error).context("Cannot inspect partial download"),
    };
    let usable = old.filter(|r| {
        r.url == url
            && (strong_etag(&r.validator) || strong_date(&r.validator, r.response_date.as_deref()))
            && partial_size > 0
            && r.total.is_none_or(|total| partial_size <= total)
    });
    let mut offset = if usable.is_some() { partial_size } else { 0 };
    ensure!(
        offset <= entry.max_download_bytes,
        "Partial download exceeds configured limit"
    );
    // A completed body may survive a cancelled hashing phase. A trusted publisher
    // checksum lets us finish it locally without relying on HTTP 416 behavior.
    if usable.as_ref().is_some_and(|r| r.total == Some(offset))
        && (entry.sha256.is_some() || entry.md5.is_some())
    {
        let receipt = verify_partial(library, &p, entry, url, control)?;
        control.check()?;
        fs::hard_link(&p.partial, &p.archive)?;
        fs::remove_file(&p.partial)?;
        write_json(&p.receipt, &receipt)?;
        library.remove(&p.resume)?;
        return Ok(());
    }
    control.phase("Connecting", offset, entry.download_bytes);
    let client = reqwest::Client::builder()
        .user_agent(concat!("wifi-wordlists/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                attempt.error("Too many redirects")
            } else if validate_url(attempt.url().as_str()).is_err() {
                attempt.error("Unsafe redirect URL")
            } else {
                attempt.follow()
            }
        }))
        .build()?;
    let mut request = client.get(url).header(header::ACCEPT_ENCODING, "identity");
    if let Some(r) = &usable {
        request = request
            .header(header::RANGE, format!("bytes={offset}-"))
            .header(header::IF_RANGE, &r.validator);
    }
    let mut response = cancellable_http(request.send(), control, "Download request failed").await?;
    // A crash after receiving the complete body can leave an EOF range request.
    // Without a publisher checksum, redownload rather than trusting a bare 416.
    if response.status() == StatusCode::RANGE_NOT_SATISFIABLE && offset > 0 {
        control.check()?;
        offset = 0;
        response = cancellable_http(
            client
                .get(url)
                .header(header::ACCEPT_ENCODING, "identity")
                .send(),
            control,
            "Restart request failed",
        )
        .await?;
    }
    response
        .error_for_status_ref()
        .context("Download HTTP error")?;
    let headers = response.headers();
    ensure!(
        header_text(headers, header::CONTENT_ENCODING)
            .is_none_or(|s| s.eq_ignore_ascii_case("identity")),
        "Unexpected HTTP Content-Encoding; refusing ambiguous resume bytes"
    );
    ensure!(
        !header_text(headers, header::CONTENT_TYPE)
            .is_some_and(|s| s.to_ascii_lowercase().contains("text/html")),
        "Server returned an HTML page rather than the file"
    );
    let (mut validator, mut response_date) = response_validator(headers);
    let total;
    if response.status() == StatusCode::PARTIAL_CONTENT {
        ensure!(
            offset > 0 && usable.is_some(),
            "Unexpected partial response for a full request"
        );
        let (start, end, size) = parse_range(
            &header_text(headers, header::CONTENT_RANGE).context("Missing Content-Range")?,
        )?;
        ensure!(
            start == offset && end == size - 1,
            "Server returned the wrong byte range"
        );
        ensure!(
            response
                .content_length()
                .is_none_or(|n| n == end - start + 1),
            "Range length mismatch"
        );
        ensure!(
            usable.as_ref().unwrap().total.is_none_or(|n| n == size),
            "Remote file size changed; delete the partial and restart"
        );
        let previous = usable.as_ref().unwrap();
        let previous_is_etag = strong_etag(&previous.validator);
        let field = if previous_is_etag {
            header::ETAG
        } else {
            header::LAST_MODIFIED
        };
        ensure!(
            headers
                .get(field)
                .is_none_or(|v| v.as_bytes() == previous.validator.as_bytes()),
            "Remote validator changed during resume"
        );
        // A 206 may omit validators already sent with the original response.
        // Keep the validated original, or upgrade a date to a new strong ETag.
        // Explicit weak/malformed ETags disable future date-based resumes.
        if previous_is_etag || (!strong_etag(&validator) && !headers.contains_key(header::ETAG)) {
            validator = previous.validator.clone();
            response_date = previous.response_date.clone();
        }
        total = Some(size);
    } else {
        ensure!(
            response.status() == StatusCode::OK,
            "Expected HTTP 200 or 206"
        );
        offset = 0; // Range ignored or file changed: safely restart, never append.
        total = response.content_length();
    }
    if let Some(total) = total {
        ensure!(
            total > 0 && total <= entry.max_download_bytes,
            "Remote file exceeds download limit or is empty"
        );
    }
    library.check_space(
        total
            .or(entry.download_bytes)
            .unwrap_or(16 * 1024 * 1024)
            .saturating_sub(offset),
    )?;
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(offset == 0)
        .append(offset > 0)
        .open(&p.partial)?;
    write_json(
        &p.resume,
        &Resume {
            url: url.into(),
            validator,
            total,
            response_date,
        },
    )?;
    control.phase("Downloading", offset, total);
    let mut done = offset;
    while let Some(chunk) = cancellable_http(
        response.chunk(),
        control,
        "Connection interrupted; partial download retained",
    )
    .await?
    {
        control.check()?;
        done = done
            .checked_add(chunk.len() as u64)
            .context("Download size overflow")?;
        ensure!(
            done <= entry.max_download_bytes && total.is_none_or(|n| done <= n),
            "Download exceeded its expected size/limit"
        );
        file.write_all(&chunk)?;
        control.update(done);
    }
    file.sync_all()?;
    drop(file);
    ensure!(
        total.is_none_or(|n| done == n),
        "Truncated download; partial retained"
    );
    let receipt = verify_partial(library, &p, entry, url, control)?;
    control.check()?;
    // Same-volume, atomic no-replace publication; never overwrite existing data.
    fs::hard_link(&p.partial, &p.archive).context(
        "Cannot publish archive without replacement; library must support hard links (NTFS)",
    )?;
    fs::remove_file(&p.partial)?;
    write_json(&p.receipt, &receipt)?;
    library.remove(&p.resume)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_quoted_strong_etags_are_reusable() {
        for value in ["\"\"", "\"one\"", "\"back\\slash\""] {
            assert!(strong_etag(value));
        }
        for value in [
            "",
            "W/\"one\"",
            "one",
            "\"has space\"",
            "\"embedded\"quote\"",
            "\"unterminated",
        ] {
            assert!(!strong_etag(value), "{value}");
        }
    }

    #[test]
    fn date_strength_requires_valid_dates_and_a_clock_margin() {
        let modified = "Wed, 21 Oct 2015 07:28:00 GMT";
        assert!(strong_date(modified, Some("Wed, 21 Oct 2015 07:29:00 GMT")));
        for date in [
            None,
            Some("invalid"),
            Some(modified),
            Some("Wed, 21 Oct 2015 07:28:59 GMT"),
            Some("Wed, 21 Oct 2015 07:27:00 GMT"),
        ] {
            assert!(!strong_date(modified, date));
        }
        assert!(!strong_date("invalid", Some(modified)));
    }

    #[test]
    fn range_bounds() {
        assert_eq!(parse_range("bytes 10-19/20").unwrap(), (10, 19, 20));
        for bad in [
            "bytes 20-10/30",
            "bytes 0-20/20",
            "bytes */20",
            "items 0-1/2",
            "bytes 0-1/*",
        ] {
            assert!(parse_range(bad).is_err());
        }
    }
}
