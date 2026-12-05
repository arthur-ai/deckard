//! Which destinations are inference providers. Port of `discovery/network/hosts.py`.
//!
//! A pattern matches the host itself and any subdomain of it; `*` stands for part of one
//! label. An extra entry that is an IP address or CIDR matches IP destinations instead.

use std::net::IpAddr;

use regex::Regex;

pub const KNOWN_INFERENCE_HOSTS: &[(&str, &str)] = &[
    ("api.openai.com", "OpenAI"),
    ("api.anthropic.com", "Anthropic"),
    ("bedrock-runtime.*.amazonaws.com", "Amazon Bedrock"),
    ("bedrock-runtime-fips.*.amazonaws.com", "Amazon Bedrock"),
    ("bedrock-runtime.*.api.aws", "Amazon Bedrock"),
    ("bedrock-agent-runtime.*.amazonaws.com", "Amazon Bedrock Agents"),
    ("bedrock-agent-runtime-fips.*.amazonaws.com", "Amazon Bedrock Agents"),
    ("bedrock-agent-runtime.*.api.aws", "Amazon Bedrock Agents"),
    ("bedrock-agentcore.*.amazonaws.com", "Amazon Bedrock AgentCore"),
    ("*.openai.azure.com", "Azure OpenAI"),
    ("*.services.ai.azure.com", "Azure AI Foundry"),
    ("generativelanguage.googleapis.com", "Google Gemini API"),
    ("aiplatform.googleapis.com", "Google Vertex AI"),
    ("*-aiplatform.googleapis.com", "Google Vertex AI"),
    ("api.mistral.ai", "Mistral AI"),
    ("api.cohere.com", "Cohere"),
    ("api.cohere.ai", "Cohere"),
    ("api.groq.com", "Groq"),
    ("openrouter.ai", "OpenRouter"),
    ("api.together.xyz", "Together AI"),
    ("api.together.ai", "Together AI"),
    ("api.deepseek.com", "DeepSeek"),
    ("api.x.ai", "xAI"),
    ("api.perplexity.ai", "Perplexity"),
    ("api.fireworks.ai", "Fireworks AI"),
];

pub const MAX_EXTRA_DESTINATIONS: usize = 100;
const ONE_LABEL_PART: &str = "[a-z0-9-]+";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferenceDestination {
    pub pattern: String,
    pub provider: String,
}

/// An `ipaddress` network: an address and a prefix length.
#[derive(Debug, Clone, Copy)]
pub struct Network {
    addr: IpAddr,
    prefix: u8,
}

impl Network {
    fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip) {
            (IpAddr::V4(n), IpAddr::V4(a)) => {
                let mask = if self.prefix == 0 { 0 } else { u32::MAX << (32 - self.prefix as u32) };
                u32::from(n) & mask == u32::from(a) & mask
            }
            (IpAddr::V6(n), IpAddr::V6(a)) => {
                let mask = if self.prefix == 0 { 0 } else { u128::MAX << (128 - self.prefix as u32) };
                u128::from(n) & mask == u128::from(a) & mask
            }
            _ => false,
        }
    }
}

/// `ipaddress.ip_address`.
pub fn ip_address(text: &str) -> Option<IpAddr> {
    text.parse().ok()
}

/// `ipaddress.ip_network(entry, strict=False)`.
pub fn network(entry: &str) -> Option<Network> {
    let (addr, prefix) = match entry.split_once('/') {
        None => (entry, None),
        Some((a, p)) => (a, Some(p)),
    };
    let addr: IpAddr = addr.parse().ok()?;
    let max = if addr.is_ipv4() { 32 } else { 128 };
    let prefix = match prefix {
        None => max,
        Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            let n: u32 = p.parse().ok()?;
            if n > max as u32 {
                return None;
            }
            n as u8
        }
        Some(p) if addr.is_ipv4() => netmask_prefix(p)?,
        Some(_) => return None,
    };
    Some(Network { addr, prefix })
}

/// An IPv4 netmask (or hostmask) as a prefix length.
fn netmask_prefix(text: &str) -> Option<u8> {
    let mask = u32::from(text.parse::<std::net::Ipv4Addr>().ok()?);
    let ones = mask.leading_ones();
    if mask.checked_shl(ones).unwrap_or(0) == 0 {
        return Some(ones as u8);
    }
    let inverted = !mask;
    let ones = inverted.leading_ones();
    (inverted.checked_shl(ones).unwrap_or(0) == 0).then_some(ones as u8)
}

fn pattern_regex(pattern: &str) -> String {
    pattern
        .split('.')
        .map(|label| label.split('*').map(regex::escape).collect::<Vec<_>>().join(ONE_LABEL_PART))
        .collect::<Vec<_>>()
        .join(r"\.")
}

/// `destination_problem`.
pub fn destination_problem(entry: &str) -> Option<&'static str> {
    if network(entry).is_some() {
        return None;
    }
    let labels: Vec<&str> = entry.split('.').collect();
    if labels.len() < 2 {
        return Some("needs at least two labels, e.g. llm.example.com, or a CIDR");
    }
    if entry.chars().count() > 253 {
        return Some("is longer than a hostname can be");
    }
    let label = Regex::new(r"^(?:[a-z0-9-]*\*[a-z0-9-]*|[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)$").unwrap();
    if labels.iter().any(|l| l.matches('*').count() > 1 || !label.is_match(l)) {
        return Some(
            "may hold only letters, digits, '-' and '.', with '*' standing for part of one label, or be an IP address or CIDR",
        );
    }
    if labels.last().is_some_and(|l| l.contains('*')) {
        return Some("cannot have '*' in its last label");
    }
    None
}

/// `DestinationMatcher`.
pub struct DestinationMatcher {
    pub networks: Vec<(Network, InferenceDestination)>,
    pub hosts: Vec<InferenceDestination>,
    any: Regex,
    each: Vec<(Regex, usize)>,
}

impl DestinationMatcher {
    pub fn new(extra: &[String]) -> Self {
        let mut hosts: Vec<(String, String)> =
            KNOWN_INFERENCE_HOSTS.iter().map(|(p, n)| (p.to_string(), n.to_string())).collect();
        let mut networks = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for entry in extra {
            if !seen.insert(entry.clone()) {
                continue;
            }
            if let Some(n) = network(entry) {
                networks.push((n, InferenceDestination { pattern: entry.clone(), provider: entry.clone() }));
            } else if !KNOWN_INFERENCE_HOSTS.iter().any(|(p, _)| p == entry) {
                hosts.push((entry.clone(), entry.clone()));
            }
        }
        let hosts: Vec<InferenceDestination> =
            hosts.into_iter().map(|(pattern, provider)| InferenceDestination { pattern, provider }).collect();
        let alternatives = hosts.iter().map(|h| pattern_regex(&h.pattern)).collect::<Vec<_>>().join("|");
        let any = Regex::new(&format!(r"^(?:{ONE_LABEL_PART}\.)*(?:{alternatives})$")).unwrap();
        let each = hosts
            .iter()
            .enumerate()
            .map(|(i, h)| (Regex::new(&format!(r"^(?:{ONE_LABEL_PART}\.)*{}$", pattern_regex(&h.pattern))).unwrap(), i))
            .collect();
        DestinationMatcher { networks, hosts, any, each }
    }

    /// `match`.
    pub fn matches(&self, destination: &str) -> Option<&InferenceDestination> {
        let name = deckard_core::py::strip(destination).to_lowercase();
        let name = name.trim_end_matches('.');
        if let Some(address) = ip_address(name.trim_matches(['[', ']'])) {
            return self.networks.iter().find(|(n, _)| n.contains(address)).map(|(_, d)| d);
        }
        if !self.any.is_match(name) {
            return None;
        }
        self.each.iter().find(|(r, _)| r.is_match(name)).map(|(_, i)| &self.hosts[*i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_known_and_extra() {
        let m = DestinationMatcher::new(&["llm.corp.internal".into(), "10.1.0.0/16".into()]);
        assert_eq!(m.matches("API.OpenAI.com.").unwrap().provider, "OpenAI");
        assert_eq!(m.matches("x.bedrock-runtime.us-east-1.amazonaws.com").unwrap().provider, "Amazon Bedrock");
        assert_eq!(m.matches("eu-aiplatform.googleapis.com").unwrap().provider, "Google Vertex AI");
        assert_eq!(m.matches("llm.corp.internal").unwrap().provider, "llm.corp.internal");
        assert_eq!(m.matches("10.1.2.3").unwrap().provider, "10.1.0.0/16");
        assert!(m.matches("10.2.0.1").is_none());
        assert!(m.matches("example.com").is_none());
        assert!(m.matches("notapi.openai.com.evil").is_none());
    }

    #[test]
    fn problems() {
        assert!(destination_problem("10.0.0.0/8").is_none());
        assert!(destination_problem("10.0.0.0/255.0.0.0").is_none());
        assert!(destination_problem("llm").is_some());
        assert!(destination_problem("a.*").is_some());
        assert!(destination_problem("*-x.corp.com").is_none());
        assert!(destination_problem("a_b.com").is_some());
    }
}
