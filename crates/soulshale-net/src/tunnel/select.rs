//! Choosing a relay (#679): the relay host's DNS name may stand for several relays (one address
//! each). Every address is probed (the time to the answer, and the load and room the relay
//! reports); the server connects to the best relay that takes new tunnels and fails over to the
//! next. `tunnel.relay-pin` keeps it on one relay. One address is used as it is, without a probe.

use soulshale_platform::time::Duration;
use std::net::SocketAddr;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// First bytes of a probe.
const PROBE_MAGIC: &[u8; 8] = b"SSRPROB1";
/// A probe that takes longer counts as failed.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Addresses probed at most.
const MAX_ADDRESSES: usize = 16;

/// A relay to try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Candidate {
    /// Its tunnel port.
    pub addr: SocketAddr,
    /// Its id (empty when unknown).
    pub id: String,
    /// The host name its certificate is checked against.
    pub tls_name: String,
    /// Time to the probe's answer.
    pub rtt: Option<Duration>,
    /// Load in per mille.
    pub load: u16,
    /// It takes new tunnels.
    pub accepting: bool,
}

impl Candidate {
    /// How it is shown: the id (or address) and the time to it.
    pub fn label(&self) -> String {
        let name = if self.id.is_empty() {
            self.addr.to_string()
        } else {
            self.id.clone()
        };
        match self.rtt {
            Some(rtt) => format!("{name}, {} ms", rtt.as_millis()),
            None => name,
        }
    }

    /// Lower is better: the time to it, raised by its load; the relay used last gets a bonus
    /// so a server does not hop between equal relays.
    fn score(&self, previous: &str) -> u128 {
        let rtt = self
            .rtt
            .map_or(u128::from(u32::MAX), |r| r.as_micros().max(1));
        let mut score = rtt.saturating_mul(1000 + u128::from(self.load)) / 1000;
        if !previous.is_empty() && self.id == previous {
            score = score.saturating_mul(4) / 5;
        }
        score
    }
}

/// The host part of `host:port` (brackets of an IPv6 address removed).
pub(super) fn host_of(relay: &str) -> &str {
    let host = relay.rsplit_once(':').map_or(relay, |(h, _)| h);
    host.trim_start_matches('[').trim_end_matches(']')
}

/// The certificate name a relay reports, if it may be used for `host`: the host itself or a
/// name under the host's parent domain (`eu1.relays.example.org` for `tunnel.example.org`).
/// Anything else is ignored, so a forged probe answer cannot point the check elsewhere.
pub(super) fn tls_name(host: &str, reported: &str) -> String {
    let reported = reported.trim().trim_end_matches('.').to_ascii_lowercase();
    let parent = host
        .split_once('.')
        .map(|(_, p)| p)
        .filter(|p| p.contains('.'));
    let ok = !reported.is_empty()
        && (reported.eq_ignore_ascii_case(host)
            || parent.is_some_and(|p| reported.ends_with(&format!(".{}", p.to_ascii_lowercase()))));
    if ok { reported } else { host.to_owned() }
}

/// Probes one relay: time to the answer and what it reports.
async fn probe(addr: SocketAddr, host: &str) -> Option<Candidate> {
    let started = soulshale_platform::time::now();
    let answer = tokio::time::timeout(PROBE_TIMEOUT, async {
        let mut s = TcpStream::connect(addr).await.ok()?;
        let _ = s.set_nodelay(true);
        s.write_all(PROBE_MAGIC).await.ok()?;
        let mut len = [0u8; 2];
        s.read_exact(&mut len).await.ok()?;
        let len = usize::from(u16::from_be_bytes(len));
        if !(5..=600).contains(&len) {
            return None;
        }
        let mut body = vec![0u8; len];
        s.read_exact(&mut body).await.ok()?;
        Some(body)
    })
    .await
    .ok()??;
    let rtt = started.elapsed();
    let mut r = super::Reader(&answer);
    if r.u8()? != 1 {
        return None;
    }
    let load = u16::from_be_bytes(r.bytes(2)?.try_into().ok()?);
    let accepting = r.u8()? & 1 == 1;
    let id = r.str()?;
    let reported = r.str()?;
    Some(Candidate {
        addr,
        id,
        tls_name: tls_name(host, &reported),
        rtt: Some(rtt),
        load: load.min(1000),
        accepting,
    })
}

/// The relays to try, best first. `previous` is the id of the relay used last.
pub(super) async fn candidates(
    relay: &str,
    pin: &str,
    previous: &str,
) -> Result<Vec<Candidate>, String> {
    let found = tokio::time::timeout(super::STEP_TIMEOUT, tokio::net::lookup_host(relay)).await;
    let mut addrs: Vec<SocketAddr> = match found {
        Ok(Ok(a)) => a.collect(),
        Ok(Err(e)) => return Err(format!("cannot resolve {relay}: {e}")),
        Err(_) => return Err(format!("cannot resolve {relay}: timed out")),
    };
    let mut seen = std::collections::HashSet::new();
    addrs.retain(|a| seen.insert(*a));
    addrs.truncate(MAX_ADDRESSES);
    let host = host_of(relay);
    let plain = |addr| Candidate {
        addr,
        id: String::new(),
        tls_name: host.to_owned(),
        rtt: None,
        load: 0,
        accepting: true,
    };
    if addrs.is_empty() {
        return Err(format!("{relay} has no address"));
    }
    if addrs.len() == 1 && pin.is_empty() {
        return Ok(addrs.into_iter().map(plain).collect());
    }
    let mut probes = tokio::task::JoinSet::new();
    for addr in &addrs {
        let (addr, host) = (*addr, host.to_owned());
        probes.spawn(async move { probe(addr, &host).await });
    }
    let mut answered = Vec::new();
    while let Some(done) = probes.join_next().await {
        if let Ok(Some(c)) = done {
            answered.push(c);
        }
    }
    if !pin.is_empty() {
        answered.retain(|c| c.id == pin);
        if answered.is_empty() {
            return Err(format!(
                "the relay {pin} (tunnel.relay-pin) does not answer at {relay}"
            ));
        }
    }
    if answered.is_empty() {
        // Relays that do not answer probes: try them in the order DNS gave.
        return Ok(addrs.into_iter().map(plain).collect());
    }
    answered.sort_by_key(|c| (!c.accepting, c.score(previous)));
    Ok(answered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: &str, rtt_ms: u64, load: u16, accepting: bool) -> Candidate {
        Candidate {
            addr: SocketAddr::from(([127, 0, 0, 1], 1)),
            id: id.into(),
            tls_name: String::new(),
            rtt: Some(Duration::from_millis(rtt_ms)),
            load,
            accepting,
        }
    }

    #[test]
    fn the_best_relay_comes_first() {
        let mut list = [
            c("far", 120, 0, true),
            c("near-full", 10, 0, false),
            c("near-busy", 20, 900, true),
            c("near", 25, 100, true),
        ];
        list.sort_by_key(|c| (!c.accepting, c.score("")));
        let order: Vec<&str> = list.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(order, ["near", "near-busy", "far", "near-full"]);
        // The relay used last wins a close race.
        let mut close = [c("a", 20, 0, true), c("b", 22, 0, true)];
        close.sort_by_key(|c| c.score("b"));
        assert_eq!(close[0].id, "b");
    }

    #[test]
    fn certificate_names_stay_in_the_domain() {
        let host = "tunnel.example.org";
        assert_eq!(tls_name(host, ""), host);
        assert_eq!(
            tls_name(host, "eu1.relays.example.org"),
            "eu1.relays.example.org"
        );
        assert_eq!(tls_name(host, "evil.example.com"), host);
        assert_eq!(tls_name(host, "example.org.evil.net"), host);
        assert_eq!(tls_name("relay.org", "x.org"), "relay.org");
        assert_eq!(host_of("[2001:db8::1]:25580"), "2001:db8::1");
    }
}
