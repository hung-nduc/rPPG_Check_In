//! Header and cookie rewriting between the hub (https://host:8443) and the webview
//! (http://127.0.0.1:port), and the checks that keep other local programs out. Pure functions.

use subtle::ConstantTimeEq;

/// Name of the cookie that proves a request comes from this app's webview.
pub const APP_COOKIE: &str = "rppg_app";

/// `Set-Cookie` toward the webview: no `Domain` (the cookie belongs to 127.0.0.1) and no `Secure`
/// (the webview talks plain HTTP to the local proxy). Everything else is kept (HttpOnly, SameSite,
/// Path, Max-Age).
pub fn set_cookie_for_webview(v: &str) -> String {
    v.split(';')
        .enumerate()
        .filter(|(i, part)| {
            if *i == 0 {
                return true;
            }
            let name = part
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            name != "domain" && name != "secure"
        })
        .map(|(_, p)| p.trim())
        .collect::<Vec<_>>()
        .join("; ")
}

/// `Location` toward the webview: a redirect to the hub itself becomes a path on the proxy, any
/// other target is left alone (the navigation guard of the window blocks it).
pub fn location_for_webview(loc: &str, hosts: &[&str], tls_port: u16, http_port: u16) -> String {
    for (scheme, port, default) in [("https", tls_port, 443), ("http", http_port, 80)] {
        for host in hosts {
            let mut prefixes = vec![format!("{scheme}://{host}:{port}")];
            if port == default {
                prefixes.push(format!("{scheme}://{host}"));
            }
            for prefix in prefixes {
                if let Some(rest) = strip_prefix_ci(loc, &prefix) {
                    if rest.is_empty() {
                        return "/".into();
                    }
                    if rest.starts_with('/') {
                        return rest.into();
                    }
                    if rest.starts_with('?') {
                        return format!("/{rest}");
                    }
                }
            }
        }
    }
    loc.to_string()
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    (s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix))
    .then(|| &s[prefix.len()..])
}

/// `Origin` or `Referer` toward the hub: the proxy's own origin becomes the hub's.
pub fn origin_for_hub(v: &str, local_origin: &str, hub_origin: &str) -> String {
    match v.strip_prefix(local_origin) {
        Some(rest) => format!("{hub_origin}{rest}"),
        None => v.to_string(),
    }
}

/// The `Cookie` header toward the hub: the app's own cookie is removed (the hub never sees it).
pub fn cookie_for_hub(cookie: &str) -> Option<String> {
    let kept: Vec<&str> = cookie
        .split(';')
        .map(str::trim)
        .filter(|c| !c.is_empty() && c.split('=').next() != Some(APP_COOKIE))
        .collect();
    (!kept.is_empty()).then(|| kept.join("; "))
}

/// Does the `Cookie` header hold `rppg_app=<secret>`? Constant-time on the value.
pub fn cookie_has_secret(cookie: &str, secret: &str) -> bool {
    cookie.split(';').map(str::trim).any(|c| {
        c.strip_prefix(APP_COOKIE)
            .and_then(|r| r.strip_prefix('='))
            .is_some_and(|v| v.as_bytes().ct_eq(secret.as_bytes()).into())
    })
}

/// `Host` must be exactly the proxy's own address (no DNS rebinding through a name).
pub fn host_ok(host: Option<&str>, port: u16) -> bool {
    host == Some(format!("127.0.0.1:{port}").as_str())
}

/// `Origin`, when present, must be the proxy's own. Absent is fine (same-origin GETs, the
/// webview's own navigations).
pub fn origin_ok(origin: Option<&str>, port: u16) -> bool {
    origin.is_none_or(|o| o == format!("http://127.0.0.1:{port}"))
}

/// The `next` of the start URL: a path on the proxy, never another site.
pub fn safe_next(next: &str) -> &str {
    if next.starts_with('/') && !next.starts_with("//") && !next.contains(['\\', '\r', '\n']) {
        next
    } else {
        "/system"
    }
}

/// Headers that belong to one connection and are not passed on.
pub fn hop_by_hop(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection"
            | "keep-alive"
            | "proxy-connection"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_cookie_loses_domain_and_secure() {
        assert_eq!(
            set_cookie_for_webview(
                "rppg_session=abc; Domain=plutoniumhost.local; Path=/; Max-Age=43200; Secure; HttpOnly; SameSite=Strict"
            ),
            "rppg_session=abc; Path=/; Max-Age=43200; HttpOnly; SameSite=Strict"
        );
        // case does not matter; a cookie value that looks like an attribute is kept
        assert_eq!(
            set_cookie_for_webview("a=secure; SECURE; domain=x.y; HttpOnly"),
            "a=secure; HttpOnly"
        );
        // the hub's own cookies pass through unchanged
        let own = "rppg_session=abc; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200";
        assert_eq!(set_cookie_for_webview(own), own);
        assert_eq!(set_cookie_for_webview("a=; Max-Age=0"), "a=; Max-Age=0");
    }

    #[test]
    fn location_to_the_hub_becomes_a_path() {
        let hosts = ["plutoniumhost.local", "192.168.88.253"];
        let f = |l: &str| location_for_webview(l, &hosts, 8443, 8080);
        assert_eq!(f("/login?next=%2Fsystem"), "/login?next=%2Fsystem");
        assert_eq!(f("https://plutoniumhost.local:8443/system"), "/system");
        assert_eq!(f("https://PlutoniumHost.local:8443/a?b=1"), "/a?b=1");
        assert_eq!(f("http://192.168.88.253:8080/login"), "/login");
        assert_eq!(f("https://192.168.88.253:8443"), "/");
        assert_eq!(f("https://192.168.88.253:8443?x=1"), "/?x=1");
        // other hosts, other ports, look-alikes: untouched
        assert_eq!(
            f("https://evil.example/system"),
            "https://evil.example/system"
        );
        assert_eq!(
            f("https://plutoniumhost.local:9999/x"),
            "https://plutoniumhost.local:9999/x"
        );
        assert_eq!(
            f("https://plutoniumhost.local.evil.com:8443/x"),
            "https://plutoniumhost.local.evil.com:8443/x"
        );
        assert_eq!(
            f("https://plutoniumhost.local/x"),
            "https://plutoniumhost.local/x"
        );
    }

    #[test]
    fn origin_and_cookie_toward_the_hub() {
        assert_eq!(
            origin_for_hub(
                "http://127.0.0.1:5000/system",
                "http://127.0.0.1:5000",
                "https://h:8443"
            ),
            "https://h:8443/system"
        );
        assert_eq!(
            origin_for_hub("https://x", "http://127.0.0.1:5000", "https://h:8443"),
            "https://x"
        );
        assert_eq!(
            cookie_for_hub("rppg_app=SECRET; rppg_session=abc").as_deref(),
            Some("rppg_session=abc")
        );
        assert_eq!(cookie_for_hub("rppg_app=SECRET"), None);
        assert_eq!(
            cookie_for_hub("a=1; rppg_app=S; b=2").as_deref(),
            Some("a=1; b=2")
        );
        // a cookie whose name only starts with the app's is not removed
        assert_eq!(
            cookie_for_hub("rppg_app2=1").as_deref(),
            Some("rppg_app2=1")
        );
    }

    #[test]
    fn local_secret_check() {
        let s = "0123456789abcdef";
        assert!(cookie_has_secret("rppg_app=0123456789abcdef", s));
        assert!(cookie_has_secret("x=1; rppg_app=0123456789abcdef; y=2", s));
        assert!(!cookie_has_secret("", s));
        assert!(!cookie_has_secret("rppg_app=0123456789abcdee", s));
        assert!(!cookie_has_secret("rppg_app=0123456789abcdef0", s));
        assert!(!cookie_has_secret("rppg_app=", s));
        assert!(!cookie_has_secret("xrppg_app=0123456789abcdef", s));
        assert!(!cookie_has_secret("rppg_session=0123456789abcdef", s));
    }

    #[test]
    fn host_origin_and_next() {
        assert!(host_ok(Some("127.0.0.1:5000"), 5000));
        assert!(!host_ok(Some("localhost:5000"), 5000));
        assert!(!host_ok(Some("127.0.0.1:5001"), 5000));
        assert!(!host_ok(Some("evil.com"), 5000));
        assert!(!host_ok(None, 5000));
        assert!(origin_ok(None, 5000));
        assert!(origin_ok(Some("http://127.0.0.1:5000"), 5000));
        assert!(!origin_ok(Some("https://evil.com"), 5000));
        assert!(!origin_ok(Some("http://127.0.0.1:5001"), 5000));
        assert_eq!(safe_next("/system"), "/system");
        assert_eq!(safe_next("/admin?a=1"), "/admin?a=1");
        assert_eq!(safe_next("//evil.com"), "/system");
        assert_eq!(safe_next("https://evil.com"), "/system");
        assert_eq!(safe_next("/a\r\nSet-Cookie: x"), "/system");
        assert!(hop_by_hop("Transfer-Encoding") && !hop_by_hop("Content-Type"));
    }
}
