//! The core data of OpenVox, extracted from its sources (see tools/extract.rb).

use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub struct ParamInfo {
    pub doc: String,
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub namevar: bool,
}

#[derive(Deserialize)]
pub struct TypeInfo {
    pub doc: String,
    pub params: BTreeMap<String, ParamInfo>,
}

#[derive(Deserialize)]
pub struct Builtins {
    pub version: String,
    pub types: BTreeMap<String, TypeInfo>,
    pub metaparams: BTreeMap<String, ParamInfo>,
    pub functions: BTreeMap<String, String>,
    #[serde(default)]
    pub signatures: BTreeMap<String, Vec<Signature>>,
}

#[derive(Deserialize)]
pub struct Signature {
    /// (type, name, mark): "?" optional, "*" or "+" repeated, "&" block.
    pub params: Vec<(String, String, String)>,
    pub returns: Option<String>,
}

pub fn load(major: &str) -> Builtins {
    let json = if major.starts_with('8') { include_str!("../data/openvox8.json") } else { include_str!("../data/openvox9.json") };
    serde_json::from_str(json).expect("invalid embedded data")
}

pub const KEYWORDS: &[(&str, &str)] = &[
    ("class", "class nom (\n  $1\n) {\n  $0\n}"),
    ("define", "define nom (\n  $1\n) {\n  $0\n}"),
    ("node", "node 'nom' {\n  $0\n}"),
    ("function", "function nom() >> Any {\n  $0\n}"),
    ("type", "type Nom = String"),
    ("if", "if $1 {\n  $0\n}"),
    ("elsif", "elsif $1 {\n  $0\n}"),
    ("else", "else {\n  $0\n}"),
    ("unless", "unless $1 {\n  $0\n}"),
    ("case", "case $1 {\n  default: {\n    $0\n  }\n}"),
    ("default", "default"),
    ("inherits", "inherits"),
    ("true", "true"),
    ("false", "false"),
    ("undef", "undef"),
    ("and", "and"),
    ("or", "or"),
    ("in", "in"),
];

pub const DATA_TYPES: &[&str] = &[
    "Any",
    "Array",
    "Binary",
    "Boolean",
    "Callable",
    "CatalogEntry",
    "Class",
    "Collection",
    "Data",
    "Default",
    "Deferred",
    "Enum",
    "Error",
    "Float",
    "Hash",
    "Init",
    "Integer",
    "Iterable",
    "Iterator",
    "NotUndef",
    "Numeric",
    "Object",
    "Optional",
    "Pattern",
    "Regexp",
    "Resource",
    "RichData",
    "Scalar",
    "ScalarData",
    "SemVer",
    "SemVerRange",
    "Sensitive",
    "String",
    "Struct",
    "Timespan",
    "Timestamp",
    "Tuple",
    "Type",
    "Undef",
    "URI",
    "Variant",
];

pub const FACTS: &[&str] = &[
    "aio_agent_version",
    "augeas",
    "disks",
    "dmi",
    "env_windows_installdir",
    "facterversion",
    "filesystems",
    "fips_enabled",
    "identity",
    "is_virtual",
    "kernel",
    "kernelmajversion",
    "kernelrelease",
    "kernelversion",
    "load_averages",
    "memory",
    "mountpoints",
    "networking",
    "os",
    "partitions",
    "path",
    "processors",
    "puppetversion",
    "ruby",
    "ssh",
    "system_uptime",
    "timezone",
    "virtual",
];

pub const LEGACY_FACTS: &[(&str, &str)] = &[
    ("osfamily", "os']['family"),
    ("operatingsystem", "os']['name"),
    ("operatingsystemrelease", "os']['release']['full"),
    ("operatingsystemmajrelease", "os']['release']['major"),
    ("architecture", "os']['architecture"),
    ("hardwaremodel", "os']['hardware"),
    ("lsbdistcodename", "os']['distro']['codename"),
    ("lsbdistid", "os']['distro']['id"),
    ("hostname", "networking']['hostname"),
    ("fqdn", "networking']['fqdn"),
    ("domain", "networking']['domain"),
    ("ipaddress", "networking']['ip"),
    ("ipaddress6", "networking']['ip6"),
    ("macaddress", "networking']['mac"),
    ("netmask", "networking']['netmask"),
    ("processorcount", "processors']['count"),
    ("physicalprocessorcount", "processors']['physicalcount"),
    ("memorysize", "memory']['system']['total"),
    ("memoryfree", "memory']['system']['available"),
    ("selinux", "os']['selinux']['enabled"),
];
