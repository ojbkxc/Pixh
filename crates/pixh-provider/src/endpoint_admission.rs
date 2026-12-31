//! Public HTTPS destination admission shared by all operating systems.
//! Classifies literals before reqwest dispatch (Hyper skips DNS for literals)
//! and validates every answer inside the connector's actual resolver.
//! No proxy, redirect, alternate resolver override or second DNS preflight.
//! Caller authorization of the canonical endpoint is still required.
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::{
    future::Future,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::Arc,
};

const MAX_DNS_ANSWERS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DestinationDenied;

impl std::fmt::Display for DestinationDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("destination denied")
    }
}
impl std::error::Error for DestinationDenied {}

/// Conservative public unicast classification. Special-purpose service
/// networks (even globally reachable anycast assignments) are not generic
/// AI endpoints. Reviewed against IANA IPv4/IPv6 special-purpose registries,
/// 2026-12-31. IPv4-mapped IPv6 represents an IPv4 socket destination and is
/// classified using the same IPv4 rule.
pub(crate) fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !matches!(
                (a, b, c),
                (0 | 10 | 127, _, _)
                    | (100, 64..=127, _)
                    | (169, 254, _)
                    | (172, 16..=31, _)
                    | (192, 0, 0 | 2)
                    | (192, 31, 196)
                    | (192, 52, 193)
                    | (192, 88, 99)
                    | (192, 168, _)
                    | (192, 175, 48)
                    | (198, 18 | 19, _)
                    | (198, 51, 100)
                    | (203, 0, 113)
                    | (224..=255, _, _)
            )
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return public_ip(IpAddr::V4(v4));
            }
            let [a, b, c, _, _, _, _, _] = v6.segments();
            // Current global unicast block 2000::/3. Exclude protocol and
            // transition assignments, documentation and AS112 service.
            (a & 0xe000) == 0x2000
                && !((a == 0x2001 && (b <= 0x01ff || b == 0x0db8))
                    || a == 0x2002
                    || (a == 0x2620 && b == 0x004f && c == 0x8000)
                    || (a == 0x3fff && (b & 0xf000) == 0))
        }
    }
}

pub(crate) fn public_host(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return public_ip(ip);
    }
    // Reject single-label and local discovery names before OS resolution.
    // URL parser already canonicalizes host case and IDNA.
    let domain = bare.trim_end_matches('.').to_ascii_lowercase();
    domain.contains('.')
        && !domain.ends_with(".localhost")
        && !domain.ends_with(".local")
        && domain != "home.arpa"
        && !domain.ends_with(".home.arpa")
        && !domain.ends_with(".internal")
}

fn admitted_answers(mut answers: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, DestinationDenied> {
    if answers.is_empty() || answers.len() > MAX_DNS_ANSWERS {
        return Err(DestinationDenied);
    }
    for answer in &mut answers {
        if !public_ip(answer.ip()) || answer.port() != 0 {
            return Err(DestinationDenied);
        }
        if let SocketAddr::V6(v6) = answer {
            if v6.scope_id() != 0 || v6.flowinfo() != 0 {
                return Err(DestinationDenied);
            }
            if let Some(mapped) = v6.ip().to_ipv4_mapped() {
                *answer = SocketAddr::new(IpAddr::V4(mapped), 0);
            }
        }
    }
    Ok(answers)
}

type Lookup = Arc<
    dyn Fn(
            String,
        )
            -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, DestinationDenied>> + Send>>
        + Send
        + Sync,
>;

pub(crate) struct PublicResolver {
    lookup: Lookup,
}
impl PublicResolver {
    pub(crate) fn system() -> Self {
        Self {
            lookup: Arc::new(|host| {
                Box::pin(async move {
                    // The OS resolver may run an uncancellable blocking lookup.
                    // Connector/request deadlines still bound caller waiting. Return
                    // at most MAX+1 results so oversize can be rejected, not truncated.
                    let answers = tokio::net::lookup_host((host.as_str(), 0))
                        .await
                        .map_err(|_| DestinationDenied)?;
                    Ok(answers.take(MAX_DNS_ANSWERS + 1).collect())
                })
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture(lookup: Lookup) -> Self {
        Self { lookup }
    }
}
impl Resolve for PublicResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let lookup = self.lookup.clone();
        Box::pin(async move {
            if !public_host(&host) {
                return Err(Box::new(DestinationDenied) as Box<dyn std::error::Error + Send + Sync>);
            }
            let answers = admitted_answers(lookup(host).await?)?;
            // Reqwest's resolver API gives these exact SocketAddrs directly to
            // hyper-util's connector; URL port overrides 0, hostname/SNI stay
            // original. No separate resolve_to_addrs or second DNS lookup.
            Ok(Box::new(answers.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn public_address_boundaries_and_mapped_addresses() {
        for ip in [
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.0",
            "100.127.255.255",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.0",
            "172.31.255.255",
            "192.0.0.9",
            "192.0.2.1",
            "192.31.196.1",
            "192.52.193.1",
            "192.88.99.2",
            "192.168.0.1",
            "192.175.48.1",
            "198.18.0.0",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::8.8.8.8",
            "64:ff9b::808:808",
            "100::1",
            "2001::1",
            "2001:1ff::1",
            "2001:db8::1",
            "2002::1",
            "2620:4f:8000::1",
            "3fff:fff::1",
            "5f00::1",
            "fc00::1",
            "fd00:ec2::254",
            "fe80::1",
            "ff00::1",
        ] {
            assert!(
                !public_ip(ip.parse().unwrap()),
                "unexpected admission: {ip}"
            );
        }
        for ip in [
            "8.8.8.8",
            "100.63.255.255",
            "100.128.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.169.0.1",
            "198.20.0.1",
            "223.255.255.254",
            "::ffff:8.8.8.8",
            "2001:200::1",
            "2606:4700::1111",
            "3fff:1000::1",
        ] {
            assert!(public_ip(ip.parse().unwrap()), "unexpected refusal: {ip}");
        }
    }

    #[test]
    fn every_answer_must_be_public_bounded_and_unscoped() {
        let public: SocketAddr = "8.8.8.8:0".parse().unwrap();
        let private: SocketAddr = "10.0.0.1:0".parse().unwrap();
        assert!(admitted_answers(vec![]).is_err());
        assert!(admitted_answers(vec![public, private]).is_err());
        assert!(admitted_answers(vec![private, public]).is_err());
        assert!(admitted_answers(vec![public; MAX_DNS_ANSWERS + 1]).is_err());
        assert!(admitted_answers(vec!["8.8.8.8:443".parse().unwrap()]).is_err());
        assert!(
            admitted_answers(vec![SocketAddr::V6(std::net::SocketAddrV6::new(
                "2606:4700::1111".parse().unwrap(),
                0,
                0,
                2
            ))])
            .is_err()
        );
        assert_eq!(
            admitted_answers(vec!["[::ffff:8.8.8.8]:0".parse().unwrap()]).unwrap(),
            vec![public]
        );
    }

    #[tokio::test]
    async fn rebinding_is_rechecked_on_each_resolution_without_second_lookup() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let resolver = PublicResolver::fixture(Arc::new(move |_| {
            let current = count.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                Ok(if current == 0 {
                    vec![
                        "8.8.8.8:0".parse().unwrap(),
                        "[2606:4700::1111]:0".parse().unwrap(),
                    ]
                } else {
                    vec!["8.8.8.8:0".parse().unwrap(), "127.0.0.1:0".parse().unwrap()]
                })
            })
        }));
        let first: Vec<_> = resolver
            .resolve("fixture.invalid".parse().unwrap())
            .await
            .unwrap()
            .collect();
        assert_eq!(
            first,
            vec![
                "8.8.8.8:0".parse::<SocketAddr>().unwrap(),
                "[2606:4700::1111]:0".parse().unwrap()
            ]
        );
        assert!(
            resolver
                .resolve("fixture.invalid".parse().unwrap())
                .await
                .is_err()
        );
        assert!(
            resolver
                .resolve("host.local".parse().unwrap())
                .await
                .is_err()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
