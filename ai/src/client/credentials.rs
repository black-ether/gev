use super::config::{AiConfig, AuthMethod, Provider};

/// Why a credential store could not produce a
/// credential (A6d): the D1 decision record's four
/// failure classes, distinct by construction — a
/// *missing* credential and a *broken store* are
/// different facts and surface differently, never
/// as one undifferentiated "no key".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    /// No credential exists under the reference.
    Absent,
    /// The store itself could not be reached (no
    /// backend installed, the service is down, the
    /// store file is unreadable).
    Unavailable,
    /// The store refused access (OS denial, a
    /// locked keyring the user would not unlock).
    Denied,
    /// The user cancelled the store's
    /// authentication prompt.
    Cancelled,
    /// The stored data is malformed, unparseable
    /// or untrustworthy (A6e-E4: the store
    /// boundary's integrity class, exposed at
    /// this resolver-facing shape at last — a
    /// corrupt store is never reported as a
    /// merely unavailable one).
    Integrity,
}

/// A secret value held by a credential store
/// (A6e-E1). The wrapper exists so the value's
/// formatting is controlled everywhere it can
/// appear: there is deliberately **no derived
/// `Debug`** — the hand-written impl prints a
/// redaction marker, never the value — and no
/// `Display`. The only ways to reach the value
/// are the explicit accessors, which exist for
/// the store backends and the resolver.
#[derive(Clone, PartialEq, Eq)]
pub struct CredentialSecret(String);

impl CredentialSecret {
    /// Wrap a secret value. An empty value is not
    /// a credential (the resolver already treats
    /// an empty store answer as absent), and
    /// control characters — newlines above all —
    /// have no place in a key; both are refused
    /// as store-integrity failures so a malformed
    /// value can never be stored or read back as
    /// if it were a credential.
    pub fn new(value: impl Into<String>) -> Result<CredentialSecret, CredentialError> {
        let value = value.into();
        if value.is_empty() || value.chars().any(|c| c.is_control()) {
            return Err(CredentialError::Integrity);
        }
        Ok(CredentialSecret(value))
    }

    /// The secret value, for the backend writing
    /// it or the resolver dispatching with it.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consume the wrapper and return the value
    /// (the resolver's hand-off shape).
    pub fn into_string(self) -> String {
        self.0
    }
}

impl std::fmt::Debug for CredentialSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CredentialSecret([redacted])")
    }
}

/// One stored credential (A6e-E1): the secret
/// plus the endpoint origin it is bound to (the
/// endpoint-origin binding from the D1 record).
/// Both backends store this same logical record
/// — the file backend as a TOML entry, the
/// keyring backend (E2) as an opaque envelope
/// string — so the contract suite exercises one
/// shape. `Debug` is hand-written: the origin is
/// not a secret and prints; the secret never
/// does (it defers to [`CredentialSecret`]'s
/// redacted impl).
#[derive(Clone, PartialEq, Eq)]
pub struct CredentialEnvelope {
    origin: String,
    secret: CredentialSecret,
}

impl CredentialEnvelope {
    /// Build an envelope from its parts. The
    /// origin must be a non-empty, control-free
    /// string (at resolution it is parsed through
    /// the same origin parser as the provider's
    /// current endpoint — see `endpoint_origin` —
    /// and the two origins must be equal); the
    /// secret must satisfy
    /// [`CredentialSecret::new`]. Violations are
    /// store-integrity failures.
    pub fn new(
        origin: impl Into<String>,
        secret: impl Into<String>,
    ) -> Result<Self, CredentialError> {
        let origin = origin.into();
        if origin.is_empty() || origin.chars().any(|c| c.is_control()) {
            return Err(CredentialError::Integrity);
        }
        Ok(CredentialEnvelope {
            origin,
            secret: CredentialSecret::new(secret)?,
        })
    }

    /// The bound endpoint origin.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// The secret value's wrapper.
    pub fn secret(&self) -> &CredentialSecret {
        &self.secret
    }
}

impl std::fmt::Debug for CredentialEnvelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialEnvelope")
            .field("origin", &self.origin)
            .field("secret", &self.secret)
            .finish()
    }
}

/// Why a credential-store operation failed
/// (A6e-E1): the D1 record's four failure
/// classes — carried over from [`StoreError`] —
/// plus the store-integrity class the E1 brief
/// names. An unparseable or untrustworthy stored
/// value is an **integrity** failure, never
/// [`Absent`](CredentialError::Absent): folding
/// it into absent would invite a later flow to
/// overwrite a credential the user still has.
/// No variant carries a secret value, a stored
/// file's contents, or any payload an error
/// message could leak.
///
/// [`Absent`](CredentialError::Absent)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialError {
    /// No credential exists under the identifier.
    Absent,
    /// The store itself could not be reached
    /// (no backend, service down, I/O failure).
    Unavailable,
    /// The store refused access (OS denial).
    Denied,
    /// The user cancelled the store's
    /// authentication prompt.
    Cancelled,
    /// The stored data — or a value offered to
    /// the store — is malformed, unparseable or
    /// untrustworthy (including a store path
    /// that fails the backend's safety checks).
    Integrity,
}

impl From<StoreError> for CredentialError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Absent => CredentialError::Absent,
            StoreError::Unavailable => CredentialError::Unavailable,
            StoreError::Denied => CredentialError::Denied,
            StoreError::Cancelled => CredentialError::Cancelled,
            StoreError::Integrity => CredentialError::Integrity,
        }
    }
}

impl std::fmt::Display for CredentialError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            CredentialError::Absent => "no credential exists under that identifier",
            CredentialError::Unavailable => "the credential store is unavailable",
            CredentialError::Denied => "the credential store refused access",
            CredentialError::Cancelled => "the credential store prompt was cancelled",
            CredentialError::Integrity => "the credential store's data is not trustworthy",
        };
        f.write_str(text)
    }
}

impl std::error::Error for CredentialError {}

/// The outcome of a store write (A6e-E1): the
/// A6c pre-commit / post-commit distinction at
/// the store boundary. A write either fails
/// (an `Err` — nothing was committed) or
/// commits; a commit whose read-back
/// verification or durability could not be
/// confirmed is its own outcome — never
/// reported as a clean success, never folded
/// back into a failure that claims nothing was
/// written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreWriteOutcome {
    /// The write committed and read back equal
    /// under the store's lock discipline.
    Committed,
    /// The write committed, but its verification
    /// or durability could not be confirmed.
    CommittedUnconfirmed,
}

/// The outcome of a store delete (A6e-E1).
/// Deletion is **logical** deletion: the entry
/// is removed from the store's records. No
/// backend claims physical secure erasure of
/// the underlying media.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreDeleteOutcome {
    /// The entry existed and was removed; its
    /// absence read back under the lock.
    Deleted,
    /// No entry existed under the identifier;
    /// nothing was written. (The defined
    /// delete-of-absent outcome the contract
    /// pins.)
    AlreadyAbsent,
    /// The entry was removed by a commit whose
    /// verification or durability could not be
    /// confirmed.
    DeletedUnconfirmed,
}

/// The gevcard credential-store seam (A6d): the
/// resolver asks a store for the secret named by a
/// stable credential identifier (D7) and gets back
/// the value or one of the four failure classes.
/// A6e-E1 extends the seam into the full store
/// contract — envelope get, verified put, delete
/// — as additional trait methods with unavailable
/// defaults, so the A6d resolver-facing shape is
/// unchanged and a read-only double still
/// satisfies the trait. The file backend
/// (`crate::gevcard`) and the keyring backend
/// (E2) implement the full contract, and both
/// run the same contract suite. Since A6e-E4 a
/// host installs the backend the persisted
/// policy selects (`gevcard::installed_store`)
/// and the live resolution
/// ([`resolve_key_live`]) reads the envelope
/// through this contract — origin binding, the
/// HTTPS rule and the integrity class all ride
/// on `get_credential`. A `stored` provider with
/// no store installed still refuses as
/// [`StoreError::Unavailable`] rather than ever
/// sending keyless. The value a store returns
/// exists only in the resolution outcome: it is
/// handed to the worker call and the logger's
/// scrub set, never into a config struct or a
/// file (see `KeyResolution`).
pub trait CredentialStore: Send + Sync {
    /// Resolve the secret stored under the stable
    /// credential identifier `credential`.
    fn resolve_credential(&self, credential: &str) -> Result<String, StoreError>;

    /// Fetch the full stored record (bound
    /// origin + secret) under the identifier.
    /// The default is a store that cannot do
    /// this: [`CredentialError::Unavailable`].
    fn get_credential(&self, credential: &str) -> Result<CredentialEnvelope, CredentialError> {
        let _ = credential;
        Err(CredentialError::Unavailable)
    }

    /// Store (or replace) the record under the
    /// identifier, verified before success is
    /// reported (see [`StoreWriteOutcome`]). The
    /// default is a store that cannot do this:
    /// [`CredentialError::Unavailable`].
    fn put_credential(
        &self,
        credential: &str,
        envelope: &CredentialEnvelope,
    ) -> Result<StoreWriteOutcome, CredentialError> {
        let _ = (credential, envelope);
        Err(CredentialError::Unavailable)
    }

    /// Logically delete the record under the
    /// identifier (see [`StoreDeleteOutcome`]).
    /// The default is a store that cannot do
    /// this: [`CredentialError::Unavailable`].
    fn delete_credential(&self, credential: &str) -> Result<StoreDeleteOutcome, CredentialError> {
        let _ = credential;
        Err(CredentialError::Unavailable)
    }
}

/// The outcome of resolving one provider's key
/// (A6d): the resolver's dispatch on the auth
/// method (D3 — exactly one source is consulted,
/// never a chain). The classes keep the facts the
/// refusal surfaces and the setup notices must
/// distinguish: keyless-by-design is not a missing
/// credential, and a store failure is not an
/// absent credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyResolution {
    /// A key value was resolved. This variant is
    /// the only place a secret value exists in the
    /// resolution surface.
    Key(String),
    /// The method is `none`: no key is sent, by
    /// design.
    NoKey,
    /// The `env` method's variable is unset or
    /// empty: the credential the config expects is
    /// absent.
    Missing,
    /// The `stored` method's reference names no
    /// credential in the store (including a store
    /// that answered with an empty value).
    CredentialAbsent,
    /// The credential store could not be reached
    /// (no backend installed for the persisted
    /// policy, the service down, the store file
    /// unreadable).
    StoreUnavailable,
    /// The credential store refused access.
    StoreDenied,
    /// The user cancelled the store's
    /// authentication prompt.
    StoreCancelled,
    /// The stored data is malformed, unparseable
    /// or untrustworthy (A6e-E4): the store's
    /// integrity class, distinct at the resolver
    /// boundary at last — never folded into
    /// `StoreUnavailable` (the E1 interim fold,
    /// retired here).
    StoreIntegrity,
    /// The credential's bound origin (recorded
    /// in its envelope at storage time) does not
    /// match the provider's current endpoint
    /// origin (A6e-E4, D8): the credential is
    /// released only to the origin it was bound
    /// to, so a re-pointed endpoint — hand-edited
    /// or otherwise — cannot draw it. Distinct
    /// from absence: the credential exists, and
    /// is being withheld.
    OriginMismatch,
    /// The provider's endpoint is not an HTTPS
    /// origin and is not a loopback HTTP origin
    /// (A6e-E4): a stored credential is released
    /// only to HTTPS destinations, loopback HTTP
    /// (localhost / 127.0.0.0/8 / ::1) excepted.
    /// Never a silent send, never a downgrade to
    /// keyless.
    InsecureDestination,
}

impl KeyResolution {
    /// The resolved key value, when there is one.
    pub fn key(&self) -> Option<&str> {
        match self {
            KeyResolution::Key(value) => Some(value),
            _ => None,
        }
    }

    /// The resolved key value, owned.
    pub fn into_key(self) -> Option<String> {
        match self {
            KeyResolution::Key(value) => Some(value),
            _ => None,
        }
    }
}

/// The one dispatch (D3): consult exactly the
/// source the method names. `env` reads the named
/// variable at call time, as it always has; `none`
/// never consults anything; `stored` asks the
/// store for the referenced credential — and with
/// no store installed (this stage) reports the
/// store unavailable, so a stored provider's send
/// refuses explicitly instead of going out keyless
/// or borrowing the env variable its definition
/// happens to also carry.
fn resolve_method(
    auth: AuthMethod,
    api_key_env: &str,
    credential: &str,
    store: Option<&dyn CredentialStore>,
) -> KeyResolution {
    match auth {
        AuthMethod::None => KeyResolution::NoKey,
        AuthMethod::Env => match std::env::var(api_key_env) {
            Ok(value) => {
                let value = value.trim().to_string();
                if value.is_empty() {
                    KeyResolution::Missing
                } else {
                    KeyResolution::Key(value)
                }
            }
            Err(_) => KeyResolution::Missing,
        },
        AuthMethod::Stored => {
            let Some(store) = store else {
                return KeyResolution::StoreUnavailable;
            };
            match store.resolve_credential(credential) {
                Ok(value) => {
                    let value = value.trim().to_string();
                    if value.is_empty() {
                        KeyResolution::CredentialAbsent
                    } else {
                        KeyResolution::Key(value)
                    }
                }
                Err(StoreError::Absent) => KeyResolution::CredentialAbsent,
                Err(StoreError::Unavailable) => KeyResolution::StoreUnavailable,
                Err(StoreError::Denied) => KeyResolution::StoreDenied,
                Err(StoreError::Cancelled) => KeyResolution::StoreCancelled,
                Err(StoreError::Integrity) => KeyResolution::StoreIntegrity,
            }
        }
    }
}

/// Resolve a config's key against an optional
/// credential store (A6d): the full outcome, for
/// callers that must tell the classes apart. This
/// is the A6d read shape — the store is asked
/// through its resolver-facing read
/// (`resolve_credential`) and no destination
/// validation happens here. The live send path
/// (A6e-E4) uses [`resolve_key_live`], which adds
/// the envelope read, origin binding and the
/// HTTPS rule for `stored`.
pub fn resolve_key_with_store(
    cfg: &AiConfig,
    store: Option<&dyn CredentialStore>,
) -> KeyResolution {
    resolve_method(cfg.auth, &cfg.api_key_env, &cfg.credential, store)
}

/// Resolve a provider's key against an optional
/// credential store (A6d): `resolve_key_with_store`
/// for a bare provider (the model-list fetch
/// resolves the key before any config exists).
pub fn resolve_provider_key_with_store(
    provider: &Provider,
    store: Option<&dyn CredentialStore>,
) -> KeyResolution {
    resolve_method(
        provider.auth,
        &provider.api_key_env,
        &provider.credential,
        store,
    )
}

/// Resolve a config's key with no credential
/// store: the full outcome of
/// `resolve_key_with_store` with no store. A
/// host that has installed the store selected by
/// the persisted policy (A6e-E4) resolves through
/// [`resolve_key_live`] instead.
pub fn resolve_key_outcome(cfg: &AiConfig) -> KeyResolution {
    resolve_key_with_store(cfg, None)
}

/// Read the API key the config's method provides,
/// at send time. `None` whenever resolution yields
/// no key — the config wants none, the env variable
/// is unset/empty, or a `stored` credential cannot
/// be resolved (in this stage: no store exists).
/// Callers that must tell those apart use
/// `resolve_key_outcome`.
pub fn resolve_key(cfg: &AiConfig) -> Option<String> {
    resolve_key_outcome(cfg).into_key()
}

/// `resolve_key` for a bare provider (the model-list
/// fetch resolves the key before any config exists).
pub fn resolve_provider_key(provider: &Provider) -> Option<String> {
    resolve_provider_key_with_store(provider, None).into_key()
}

/// An endpoint origin (A6e-E4, D8): scheme + host
/// + effective port, the unit a stored credential
/// is bound to. Parsed from a provider `base_url`
/// (which may carry a path — the path is not part
/// of the origin) or from an envelope's recorded
/// origin, through this one parser, so storage
/// and resolution normalize identically: the
/// scheme and host are lowercased, an explicit
/// default port and an absent port are the same
/// origin, and IPv6 hosts compare unbracketed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointOrigin {
    /// `http` or `https` (lowercased).
    pub scheme: String,
    /// The host, lowercased; an IPv6 literal
    /// without its brackets.
    pub host: String,
    /// The effective port: the explicit port, or
    /// the scheme's default.
    pub port: u16,
}

impl EndpointOrigin {
    /// Whether the origin is a loopback service:
    /// `localhost`, any 127.0.0.0/8 address, or
    /// ::1 — the local-stub and local-model-server
    /// case the HTTPS rule excepts.
    pub fn is_loopback(&self) -> bool {
        if self.host == "::1" {
            return true;
        }
        if self.host == "localhost" || self.host == "localhost." {
            return true;
        }
        // 127.0.0.0/8: a dotted quad whose first
        // octet is 127.
        let mut parts = self.host.split('.');
        let first: Option<u8> = parts.next().and_then(|p| p.parse().ok());
        if first == Some(127) {
            let rest: Vec<Option<u8>> = parts.map(|p| p.parse().ok()).collect();
            return rest.len() == 3 && rest.iter().all(|o| o.is_some());
        }
        false
    }

    /// The canonical string form, the shape a
    /// setup flow records as an envelope's bound
    /// origin: `scheme://host:port`, the port
    /// always explicit, an IPv6 host bracketed.
    pub fn canonical(&self) -> String {
        if self.host.contains(':') {
            format!("{}://[{}]:{}", self.scheme, self.host, self.port)
        } else {
            format!("{}://{}:{}", self.scheme, self.host, self.port)
        }
    }
}

/// Parse an endpoint origin out of a URL (a
/// provider `base_url`, or an envelope's recorded
/// origin). `None` when the value has no
/// `scheme://authority` head, an empty host, or a
/// port that does not parse — a value whose
/// origin cannot be established can never be
/// proven to match a bound origin.
pub fn endpoint_origin(url: &str) -> Option<EndpointOrigin> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .filter(|a| !a.is_empty())?;
    // Any userinfo is not part of the origin.
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (host, tail) = v6.split_once(']')?;
        let port = match tail.strip_prefix(':') {
            Some(p) => Some(p.parse::<u16>().ok()?),
            None if tail.is_empty() => None,
            None => return None,
        };
        (host.to_ascii_lowercase(), port)
    } else if authority.contains(':') {
        // A non-bracketed authority with a colon
        // carries a port; a port that is not a
        // number is not an origin.
        let (host, p) = authority.rsplit_once(':')?;
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        (host.to_ascii_lowercase(), Some(p.parse::<u16>().ok()?))
    } else {
        (authority.to_ascii_lowercase(), None)
    };
    if host.is_empty() {
        return None;
    }
    let port = port.unwrap_or(if scheme == "https" { 443 } else { 80 });
    Some(EndpointOrigin {
        scheme,
        host,
        port,
    })
}

/// Validate a stored credential's destination
/// (A6e-E4): the HTTPS rule on the destination
/// itself, then origin binding against the
/// envelope's recorded origin. Runs once per
/// request, on the origin the request will
/// actually go to.
fn validate_stored_destination(
    base_url: &str,
    bound_origin: &str,
) -> Result<(), KeyResolution> {
    let Some(dest) = endpoint_origin(base_url) else {
        // The destination's origin cannot even be
        // established: binding cannot be proven,
        // which is a mismatch, not a pass.
        return Err(KeyResolution::OriginMismatch);
    };
    if dest.scheme != "https" && !dest.is_loopback() {
        return Err(KeyResolution::InsecureDestination);
    }
    let Some(bound) = endpoint_origin(bound_origin) else {
        return Err(KeyResolution::OriginMismatch);
    };
    if bound != dest {
        return Err(KeyResolution::OriginMismatch);
    }
    Ok(())
}

/// The live stored resolution (A6e-E4): read the
/// credential's envelope from the store exactly
/// once, validate its destination (origin
/// binding, then the HTTPS rule — see
/// `validate_stored_destination`), and release
/// the secret. The caller registers the returned
/// value with the logger's redaction set and
/// dispatches with that same value; nothing here
/// re-reads the store.
fn resolve_stored_live(
    credential: &str,
    base_url: &str,
    store: &dyn CredentialStore,
) -> KeyResolution {
    let envelope = match store.get_credential(credential) {
        Ok(envelope) => envelope,
        Err(CredentialError::Absent) => return KeyResolution::CredentialAbsent,
        Err(CredentialError::Unavailable) => return KeyResolution::StoreUnavailable,
        Err(CredentialError::Denied) => return KeyResolution::StoreDenied,
        Err(CredentialError::Cancelled) => return KeyResolution::StoreCancelled,
        Err(CredentialError::Integrity) => return KeyResolution::StoreIntegrity,
    };
    if let Err(outcome) = validate_stored_destination(base_url, envelope.origin()) {
        return outcome;
    }
    let value = envelope.secret().as_str().trim().to_string();
    if value.is_empty() {
        return KeyResolution::CredentialAbsent;
    }
    KeyResolution::Key(value)
}

/// Resolve a config's key through the installed
/// store (A6e-E4): the resolution the live send
/// path uses. `env` and `none` behave exactly as
/// the A6d dispatch (`resolve_key_with_store`);
/// `stored` goes through the envelope read with
/// destination validation
/// ([`resolve_stored_live`]) — and with no store
/// installed reports `StoreUnavailable`, never a
/// keyless send and never another method.
pub fn resolve_key_live(
    cfg: &AiConfig,
    store: Option<&dyn CredentialStore>,
) -> KeyResolution {
    match cfg.auth {
        AuthMethod::Stored => match store {
            Some(store) => resolve_stored_live(&cfg.credential, &cfg.base_url, store),
            None => KeyResolution::StoreUnavailable,
        },
        _ => resolve_method(cfg.auth, &cfg.api_key_env, &cfg.credential, store),
    }
}

/// [`resolve_key_live`] for a bare provider (the
/// model-list fetch resolves the key before any
/// config exists).
pub fn resolve_provider_key_live(
    provider: &Provider,
    store: Option<&dyn CredentialStore>,
) -> KeyResolution {
    match provider.auth {
        AuthMethod::Stored => match store {
            Some(store) => {
                resolve_stored_live(&provider.credential, &provider.base_url, store)
            }
            None => KeyResolution::StoreUnavailable,
        },
        _ => resolve_method(
            provider.auth,
            &provider.api_key_env,
            &provider.credential,
            store,
        ),
    }
}
