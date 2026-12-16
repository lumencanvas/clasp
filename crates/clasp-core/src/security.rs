//! Security primitives for CLASP authentication and authorization
//!
//! This module provides a hybrid token system that works across all platforms,
//! including embedded devices with limited resources.
//!
//! # Token Types
//!
//! ## Capability Pre-Shared Keys (CPSK) - Default
//! ```text
//! Format: cpsk_<base62-random-32-chars>
//! Example: cpsk_7kX9mP2nQ4rT6vW8xZ0aB3cD5eF1gH
//! ```
//! Simple lookup-based validation, works on any device.
//!
//! ## External Tokens (PASETO/JWT) - Optional
//! ```text
//! Format: ext_<paseto-or-jwt-token>
//! ```
//! Cryptographic validation for federated identity providers.
//!
//! # Scope Format
//! ```text
//! action:pattern
//!
//! Actions:
//!   read   - SUBSCRIBE, GET
//!   write  - SET, PUBLISH
//!   admin  - Full access
//!
//! Patterns:
//!   /path/to/addr   - Exact match
//!   /path/*         - Single segment wildcard
//!   /path/**        - Multi-segment wildcard
//!
//! Examples:
//!   read:/**                 - Read everything
//!   write:/lights/**         - Control lights namespace
//!   admin:/**                - Full access
//!
//! A write scope can be limited to signal types, listed in brackets and
//! separated by `|`:
//!   write[param]:/mixer/**          - SET only
//!   write[event|stream]:/input/**   - PUBLISH events and streams only
//!
//! Types: param (SET), event, stream, gesture, timeline (PUBLISH by its
//! signal type; a PUBLISH that names none counts as an event). The list
//! limits what the scope may write; it does not change what it may read.
//! ```

use crate::address::Pattern;
use crate::types::SignalType;
use crate::{Error, Result};
use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;
use std::sync::RwLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Actions that can be performed on addresses
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// Read operations: SUBSCRIBE, GET
    Read,
    /// Write operations: SET, PUBLISH
    Write,
    /// Full access: all operations
    Admin,
    /// Act as a federation peer for the namespaces the pattern covers. It
    /// grants no read or write of its own: a peer still needs those scopes
    /// for the data it syncs.
    Federation,
}

impl Action {
    /// Check if this action allows the given operation
    pub fn allows(&self, other: Action) -> bool {
        match self {
            Action::Admin => true, // Admin allows everything
            Action::Write => matches!(other, Action::Write | Action::Read),
            Action::Read => matches!(other, Action::Read),
            Action::Federation => matches!(other, Action::Federation),
        }
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::Read => write!(f, "read"),
            Action::Write => write!(f, "write"),
            Action::Admin => write!(f, "admin"),
            Action::Federation => write!(f, "federation"),
        }
    }
}

impl FromStr for Action {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.to_lowercase().as_str() {
            "read" | "r" => Ok(Action::Read),
            "write" | "w" => Ok(Action::Write),
            "admin" | "a" | "*" => Ok(Action::Admin),
            "federation" => Ok(Action::Federation),
            _ => Err(Error::InvalidPattern(format!("unknown action: {}", s))),
        }
    }
}

/// A set of signal types, for a write scope limited to some of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SignalTypes(u8);

const SIGNAL_TYPE_NAMES: [(SignalType, &str); 5] = [
    (SignalType::Param, "param"),
    (SignalType::Event, "event"),
    (SignalType::Stream, "stream"),
    (SignalType::Gesture, "gesture"),
    (SignalType::Timeline, "timeline"),
];

impl SignalTypes {
    /// No signal types.
    pub const NONE: Self = Self(0);

    fn bit(signal: SignalType) -> u8 {
        match signal {
            SignalType::Param => 1,
            SignalType::Event => 1 << 1,
            SignalType::Stream => 1 << 2,
            SignalType::Gesture => 1 << 3,
            SignalType::Timeline => 1 << 4,
        }
    }

    /// The set holding just `signal`.
    pub fn of(signal: SignalType) -> Self {
        Self(Self::bit(signal))
    }

    /// This set with `signal` added.
    pub fn with(self, signal: SignalType) -> Self {
        Self(self.0 | Self::bit(signal))
    }

    /// Whether the set holds `signal`.
    pub fn contains(self, signal: SignalType) -> bool {
        self.0 & Self::bit(signal) != 0
    }

    /// Whether every type in this set is also in `other`.
    pub fn is_subset(self, other: SignalTypes) -> bool {
        self.0 & !other.0 == 0
    }

    /// Whether the set is empty.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The types in the set, in a fixed order.
    pub fn iter(self) -> impl Iterator<Item = SignalType> {
        SIGNAL_TYPE_NAMES
            .into_iter()
            .map(|(signal, _)| signal)
            .filter(move |signal| self.contains(*signal))
    }
}

impl fmt::Display for SignalTypes {
    /// `param|event`, the form a scope lists them in.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for (signal, name) in SIGNAL_TYPE_NAMES {
            if self.contains(signal) {
                if !first {
                    f.write_str("|")?;
                }
                f.write_str(name)?;
                first = false;
            }
        }
        Ok(())
    }
}

impl FromStr for SignalTypes {
    type Err = Error;

    /// Parse `param|event`. Names are case-insensitive; the list must not be
    /// empty.
    fn from_str(s: &str) -> Result<Self> {
        let mut set = SignalTypes::NONE;
        for name in s.split('|') {
            let name = name.trim().to_lowercase();
            let signal = SIGNAL_TYPE_NAMES
                .iter()
                .find(|(_, n)| *n == name)
                .map(|(signal, _)| *signal)
                .ok_or_else(|| {
                    Error::InvalidPattern(format!(
                        "unknown signal type '{}' (expected param, event, stream, gesture or timeline)",
                        name
                    ))
                })?;
            set = set.with(signal);
        }
        Ok(set)
    }
}

/// A scope defines what actions are allowed on which address patterns
#[derive(Debug, Clone)]
pub struct Scope {
    action: Action,
    pattern: Pattern,
    raw: String,
    /// For a write scope, the only signal types it may write. `None` allows
    /// every type.
    signals: Option<SignalTypes>,
}

impl Scope {
    /// Create a new scope from an action and pattern string
    pub fn new(action: Action, pattern_str: &str) -> Result<Self> {
        let pattern = Pattern::compile(pattern_str)?;
        Ok(Self {
            action,
            pattern,
            raw: format!("{}:{}", action, pattern_str),
            signals: None,
        })
    }

    /// Create a write scope limited to `signals`, written
    /// `write[param|event]:pattern`.
    pub fn new_write(pattern_str: &str, signals: SignalTypes) -> Result<Self> {
        if signals.is_empty() {
            return Err(Error::InvalidPattern(
                "a write scope needs at least one signal type".to_string(),
            ));
        }
        let pattern = Pattern::compile(pattern_str)?;
        Ok(Self {
            action: Action::Write,
            pattern,
            raw: format!("write[{}]:{}", signals, pattern_str),
            signals: Some(signals),
        })
    }

    /// Parse a scope from string format "action:pattern", where a write
    /// action may name signal types: "write[event|stream]:pattern"
    pub fn parse(s: &str) -> Result<Self> {
        let parts: Vec<&str> = s.splitn(2, ':').collect();
        if parts.len() != 2 {
            return Err(Error::InvalidPattern(format!(
                "scope must be in format 'action:pattern', got: {}",
                s
            )));
        }

        let (action_str, signals) = match parts[0].split_once('[') {
            None => (parts[0], None),
            Some((action_str, list)) => {
                let list = list.strip_suffix(']').ok_or_else(|| {
                    Error::InvalidPattern(format!("unclosed signal type list in scope: {}", s))
                })?;
                (action_str, Some(list.parse::<SignalTypes>()?))
            }
        };
        let action = Action::from_str(action_str)?;
        if signals.is_some() && action != Action::Write {
            return Err(Error::InvalidPattern(format!(
                "only a write scope can name signal types, got: {}",
                s
            )));
        }
        let pattern = Pattern::compile(parts[1])?;

        Ok(Self {
            action,
            pattern,
            raw: s.to_string(),
            signals,
        })
    }

    /// Check if this scope allows the given action on the given address.
    ///
    /// A write scope limited to signal types answers `false` for
    /// `Action::Write`, since the type of the write is not known here: use
    /// [`allows_write`](Self::allows_write). Its reads are not limited.
    pub fn allows(&self, action: Action, address: &str) -> bool {
        if action == Action::Write && self.signals.is_some() {
            return false;
        }
        self.action.allows(action) && self.pattern.matches(address)
    }

    /// Check if this scope allows the given action on every address that
    /// `pattern` can match (see [`Pattern::covers`]). For a pattern without
    /// wildcards this is [`allows`](Self::allows). Use it where the address
    /// is a subscription pattern or other glob: `read:/a/*` allows the
    /// address `/a/**` (its `*` matches that segment) but not the pattern.
    pub fn allows_pattern(&self, action: Action, pattern: &str) -> bool {
        if action == Action::Write && self.signals.is_some() {
            return false;
        }
        self.action.allows(action) && self.pattern.covers(pattern)
    }

    /// Check if this scope allows writing a `signal` to `address`: a SET is a
    /// param, a PUBLISH has the signal type it declares (event if none).
    pub fn allows_write(&self, address: &str, signal: SignalType) -> bool {
        let type_allowed = match self.signals {
            Some(allowed) => allowed.contains(signal),
            None => true,
        };
        self.action.allows(Action::Write) && type_allowed && self.pattern.matches(address)
    }

    /// For a write scope limited to signal types, those types.
    pub fn signal_types(&self) -> Option<SignalTypes> {
        self.signals
    }

    /// Get the action for this scope
    pub fn action(&self) -> Action {
        self.action
    }

    /// Get the pattern for this scope
    pub fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    /// Get the raw scope string
    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.raw)
    }
}

impl FromStr for Scope {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Scope::parse(s)
    }
}

/// Information about a validated token
#[derive(Debug, Clone)]
pub struct TokenInfo {
    /// Token identifier (the token itself for CPSK, or extracted ID for JWT/PASETO)
    pub token_id: String,
    /// Subject identifier (user, device, or service)
    pub subject: Option<String>,
    /// Scopes granted by this token
    pub scopes: Vec<Scope>,
    /// When the token expires (if any)
    pub expires_at: Option<SystemTime>,
    /// Additional metadata
    pub metadata: HashMap<String, String>,
}

impl TokenInfo {
    /// Create a new TokenInfo with minimal fields
    pub fn new(token_id: String, scopes: Vec<Scope>) -> Self {
        Self {
            token_id,
            subject: None,
            scopes,
            expires_at: None,
            metadata: HashMap::new(),
        }
    }

    /// Check if this token is expired.
    /// `None` expiry returns false -- tokens created with an explicit `None` expiry
    /// (e.g. by tests or embedded devices) are valid indefinitely. Production tokens
    /// should always have an expiry set via `CpskValidator::with_default_ttl`.
    pub fn is_expired(&self) -> bool {
        if let Some(expires_at) = self.expires_at {
            SystemTime::now() > expires_at
        } else {
            false
        }
    }

    /// Check if the token allows the given action on the given address
    pub fn has_scope(&self, action: Action, address: &str) -> bool {
        self.scopes
            .iter()
            .any(|scope| scope.allows(action, address))
    }

    /// Check if one scope of the token allows the given action on every
    /// address `pattern` can match, as [`Scope::allows_pattern`].
    pub fn has_scope_for_pattern(&self, action: Action, pattern: &str) -> bool {
        self.scopes
            .iter()
            .any(|scope| scope.allows_pattern(action, pattern))
    }

    /// Set the subject
    pub fn with_subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    /// Set the expiration time
    pub fn with_expires_at(mut self, expires_at: SystemTime) -> Self {
        self.expires_at = Some(expires_at);
        self
    }

    /// Set the expiration from a duration
    pub fn with_expires_in(mut self, duration: Duration) -> Self {
        self.expires_at = Some(SystemTime::now() + duration);
        self
    }

    /// Add metadata
    pub fn with_metadata(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.metadata.insert(key.into(), value.into());
        self
    }
}

/// Result of token validation
#[derive(Debug)]
pub enum ValidationResult {
    /// Token is valid
    Valid(TokenInfo),
    /// Token format not recognized by this validator
    NotMyToken,
    /// Token is invalid (wrong signature, malformed, etc.)
    Invalid(String),
    /// Token has expired
    Expired,
    /// The token could not be checked now (its store could not be read,
    /// say). Not a verdict on the token: the client may try again.
    Unavailable(String),
}

/// Trait for token validators
pub trait TokenValidator: Send + Sync + std::any::Any {
    /// Validate a token and return token information if valid
    fn validate(&self, token: &str) -> ValidationResult;

    /// Get the name of this validator (for logging)
    fn name(&self) -> &str;

    /// Returns self as Any for downcasting
    fn as_any(&self) -> &dyn std::any::Any;
}

/// Capability Pre-Shared Key (CPSK) validator
///
/// Stores tokens in memory with their associated scopes.
/// Tokens have the format: `cpsk_<base62-random-32-chars>`
pub struct CpskValidator {
    tokens: RwLock<HashMap<String, TokenInfo>>,
    default_ttl: Option<Duration>,
}

impl CpskValidator {
    /// Token prefix for CPSK tokens
    pub const PREFIX: &'static str = "cpsk_";

    /// Create a new empty CPSK validator
    pub fn new() -> Self {
        Self {
            tokens: RwLock::new(HashMap::new()),
            default_ttl: None,
        }
    }

    /// Create a new CPSK validator with a default token TTL.
    /// Tokens registered without an explicit expiry will expire after this duration.
    /// The relay uses 24h by default to prevent indefinitely-valid tokens (Phase 1.2).
    pub fn with_default_ttl(ttl: Duration) -> Self {
        Self {
            tokens: RwLock::new(HashMap::new()),
            default_ttl: Some(ttl),
        }
    }

    /// Register a token with the given scopes.
    /// If the token has no expiry and a default TTL is configured, the TTL is applied.
    pub fn register(&self, token: String, mut info: TokenInfo) {
        if info.expires_at.is_none() {
            if let Some(ttl) = self.default_ttl {
                info.expires_at = Some(SystemTime::now() + ttl);
            }
        }
        self.tokens.write().unwrap().insert(token, info);
    }

    /// Register a token exactly as given: a token without an expiry never
    /// expires, whatever the default TTL. For long-lived operator tokens
    /// such as an admin bootstrap token.
    pub fn register_without_default_ttl(&self, token: String, info: TokenInfo) {
        self.tokens.write().unwrap().insert(token, info);
    }

    /// Revoke a token
    pub fn revoke(&self, token: &str) -> bool {
        self.tokens.write().unwrap().remove(token).is_some()
    }

    /// Check if a token exists (without full validation)
    pub fn exists(&self, token: &str) -> bool {
        self.tokens.read().unwrap().contains_key(token)
    }

    /// Get the number of registered tokens
    pub fn len(&self) -> usize {
        self.tokens.read().unwrap().len()
    }

    /// Check if the validator has no tokens
    pub fn is_empty(&self) -> bool {
        self.tokens.read().unwrap().is_empty()
    }

    /// List all token IDs (for admin purposes)
    pub fn list_tokens(&self) -> Vec<String> {
        self.tokens.read().unwrap().keys().cloned().collect()
    }

    /// Generate a new CPSK token string using cryptographically secure randomness
    pub fn generate_token() -> String {
        let uuid = uuid::Uuid::new_v4();
        format!("{}{}", Self::PREFIX, uuid.as_simple())
    }
}

impl Default for CpskValidator {
    fn default() -> Self {
        Self::new()
    }
}

impl TokenValidator for CpskValidator {
    fn validate(&self, token: &str) -> ValidationResult {
        // Check prefix
        if !token.starts_with(Self::PREFIX) {
            return ValidationResult::NotMyToken;
        }

        // Look up token
        let tokens = self.tokens.read().unwrap();
        match tokens.get(token) {
            Some(info) => {
                if info.is_expired() {
                    ValidationResult::Expired
                } else {
                    ValidationResult::Valid(info.clone())
                }
            }
            None => ValidationResult::Invalid("token not found".to_string()),
        }
    }

    fn name(&self) -> &str {
        "CPSK"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// A chain of validators that tries each one in order
pub struct ValidatorChain {
    validators: Vec<Box<dyn TokenValidator>>,
}

impl ValidatorChain {
    /// Create a new empty validator chain
    pub fn new() -> Self {
        Self {
            validators: Vec::new(),
        }
    }

    /// Add a validator to the chain
    pub fn add<V: TokenValidator + 'static>(&mut self, validator: V) {
        self.validators.push(Box::new(validator));
    }

    /// Add a validator and return self for chaining
    pub fn with<V: TokenValidator + 'static>(mut self, validator: V) -> Self {
        self.add(validator);
        self
    }

    /// Validate a token using all validators in order
    pub fn validate(&self, token: &str) -> ValidationResult {
        for validator in &self.validators {
            match validator.validate(token) {
                ValidationResult::NotMyToken => continue,
                result => return result,
            }
        }
        ValidationResult::Invalid("no validator accepted the token".to_string())
    }

    /// Get the number of validators
    pub fn len(&self) -> usize {
        self.validators.len()
    }

    /// Check if chain is empty
    pub fn is_empty(&self) -> bool {
        self.validators.is_empty()
    }
}

impl TokenValidator for ValidatorChain {
    fn validate(&self, token: &str) -> ValidationResult {
        for validator in &self.validators {
            match validator.validate(token) {
                ValidationResult::NotMyToken => continue,
                result => return result,
            }
        }
        ValidationResult::Invalid("no validator accepted the token".to_string())
    }

    fn name(&self) -> &str {
        "ValidatorChain"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl Default for ValidatorChain {
    fn default() -> Self {
        Self::new()
    }
}

/// Security mode for the router
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SecurityMode {
    /// No authentication required (default for local development)
    #[default]
    Open,
    /// Token authentication required
    Authenticated,
}

impl fmt::Display for SecurityMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecurityMode::Open => write!(f, "open"),
            SecurityMode::Authenticated => write!(f, "authenticated"),
        }
    }
}

impl FromStr for SecurityMode {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.to_lowercase().as_str() {
            "open" | "none" | "off" => Ok(SecurityMode::Open),
            "authenticated" | "auth" | "token" => Ok(SecurityMode::Authenticated),
            _ => Err(Error::InvalidPattern(format!(
                "unknown security mode: {}",
                s
            ))),
        }
    }
}

/// Parse multiple scopes from a comma-separated string
pub fn parse_scopes(s: &str) -> Result<Vec<Scope>> {
    s.split(',').map(|part| Scope::parse(part.trim())).collect()
}

/// Parse a duration string like "7d", "24h", "30m", "60s"
pub fn parse_duration(s: &str) -> Result<Duration> {
    let s = s.trim();
    if s.is_empty() {
        return Err(Error::InvalidPattern("empty duration".to_string()));
    }

    let (num_str, unit) = if let Some(n) = s.strip_suffix('d') {
        (n, "d")
    } else if let Some(n) = s.strip_suffix('h') {
        (n, "h")
    } else if let Some(n) = s.strip_suffix('m') {
        (n, "m")
    } else if let Some(n) = s.strip_suffix('s') {
        (n, "s")
    } else {
        // Default to seconds
        (s, "s")
    };

    let num: u64 = num_str
        .parse()
        .map_err(|_| Error::InvalidPattern(format!("invalid duration number: {}", num_str)))?;

    let secs = match unit {
        "d" => num * 86400,
        "h" => num * 3600,
        "m" => num * 60,
        "s" => num,
        _ => unreachable!(),
    };

    Ok(Duration::from_secs(secs))
}

/// Format a SystemTime as a Unix timestamp
pub fn to_unix_timestamp(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Parse a Unix timestamp to SystemTime. Timestamps past the year 9999
/// (a token's "never") become 9999-12-31, which every platform can hold;
/// adding a larger one to the epoch panicked.
pub fn from_unix_timestamp(ts: u64) -> SystemTime {
    const YEAR_9999_END: u64 = 253_402_300_799;
    UNIX_EPOCH + Duration::from_secs(ts.min(YEAR_9999_END))
}

#[cfg(test)]
mod tests;
