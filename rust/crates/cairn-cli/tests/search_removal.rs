//! The replaced search commands and tools are gone, and nothing points to them.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use cairn_daemon::server::{DaemonConfig, serve_config};
use common::{Fixture, Run, run_cairn};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Kept CLI golden cases whose recorded output lists removed subcommands or the old telemetry key.
const RE_RECORDED: [&str; 6] = [
    "--help",
    "search --help",
    "knowledge --help",
    "memory --help",
    "metrics",
    "metrics --quality",
];

const REMOVED_COMMANDS: [&str; 6] = [
    "semantic",
    "federated-search",
    "ask",
    "knowledge search",
    "wiki search",
    "memory search",
];

/// Every CLI golden case that is neither a search case nor in `RE_RECORDED`: its label and the
/// SHA-256 of its recorded `EXIT\0STDOUT\0STDERR`.
const BASELINE_KEPT: &[(&str, &str)] = &[
    (
        "config --json",
        "da1c4c0a285a569f3ae0be0592f560e24229c97671cce6537757664490f68e95",
    ),
    (
        "config --db",
        "f622691cf3b57e7ff662ada4c7f29569441e89f408bd321271f67b363206d4d4",
    ),
    (
        "config --mcp-config",
        "d486cc26d48000a433a191aa51c5b69f8802313a7c66e3f733a447520a18d455",
    ),
    (
        "config --list",
        "0b65bff2360aa5f9a97c496bb7270646727798b1b2867046b372c266f628d9c8",
    ),
    (
        "def --json resolve_store",
        "c930292faa711410c93b83451f55da000ee8a84d8943927fada7b584b0dd62be",
    ),
    (
        "callers --json resolve_store",
        "06aa109f6c04a90dbe7000f8276d4bd9b1ac27ede930a723289fed274a7229f8",
    ),
    (
        "callees --json search_symbols",
        "419a2d3f49222f3d5426410a918dc379e0992c9d3bec4de214bcb640eaed7f35",
    ),
    (
        "impact --json search_symbols",
        "e2d31050c904ea247afa1258654d0b6b752a8100faadfb595ba69a1bfa76148a",
    ),
    (
        "impact",
        "c499fe53bb0ce4794b215e0371803c07fb84b8a2d283b33c7c73a2959f833fa5",
    ),
    (
        "deps --json cairn",
        "2c5fcf859851cdbe3cf4f32b296d89e0be988d0efa0a4c4c966fec29065422c4",
    ),
    (
        "tree cairn",
        "a2079b5235f27069e94a5038f095e0c176a3636d88412acc143084713f4387ef",
    ),
    (
        "knowledge list --json",
        "642fe74eb25ca8a76e1f0d0c6c09768da4fdc077878e3fc521238793f7eb4454",
    ),
    (
        "knowledge islands --json",
        "f56ff505e2948573454a01662d5e3db042b5157b1079e8de842f8a1a4751a2a0",
    ),
    (
        "knowledge workflow trace --json golden capture workflow",
        "a80b730cae7cacde77756a36330edc2b42a9f287c2f1dc331410ec952c88cec6",
    ),
    (
        "memory list",
        "8d0d9412eaa6a2e6021bdce5410a61424db112edd7d7f2079050e0ce349a87b7",
    ),
    (
        "status",
        "9cbf2d3076d4abf1a13f4cfc7772202a416c30bae1982a60ac2259a77bfa545d",
    ),
    (
        "status --details",
        "2bd4b2236e2d1ca40cab0128a8e330306a65735b76d86c69f178422a93f93b60",
    ),
    (
        "version",
        "f9f40cc085688939e75d8f4d941a1085195cc343c4b82993fe6658665e0da91d",
    ),
    (
        "metrics --json",
        "f6fa83081b2aca45bb79296feb7a991aed0876b93c59362f6fd87314957fc021",
    ),
    (
        "metrics --builds --json",
        "4633a578de234ca5ead60ab8fe65a7f29cbf43dfc04aac54d4732cfd7f3f1ded",
    ),
    (
        "metrics --contention",
        "ae32a936b5bd784dc05f551ae97587cda293c2d96804ee01efbf335750be2e8f",
    ),
    (
        "metrics --tasks",
        "3b0f6db837c5a716e803e76fcd5bb1967e112c8fb9e48d6f617cc814facbc462",
    ),
    (
        "sync --no-decay",
        "efb32da1348a1b4cfc937c6eefadc4c5c972f1b9d180c1aa48d1ad71c3b70f18",
    ),
    (
        "grep --json DEFAULT_DB_PATH",
        "2562118e8c48758f972290423f0681301995521b71bc1c4bdef9f318da9021ba",
    ),
    (
        "grep def resolve_store",
        "79e33c8705e5df91af01be978a597f878148a9b5aa569d4b84dfddbc623b6ce2",
    ),
    (
        "grep -i --json resolve_store",
        "869981aa2a17aee03be4b53aaa71c6427aa5440086167920464d16c50dd33c73",
    ),
    (
        "grep --fixed --max-hits 5 self.session",
        "7522a2d1ccb5ebe735a516c6101946402374904e3030d841904b210df6cda841",
    ),
    (
        "map",
        "9a51ee24dcecfc54df15df6d68bf37360a4780a22fc16e2326d424a5767534aa",
    ),
    (
        "map --json",
        "9fb8eb0864766b4fdc57e263a800945ed8b9ce722f21f85a040fdca9a56212d0",
    ),
    (
        "map --max-clusters 3 --max-hubs 2",
        "0d9da27f3fa8a034c1d9a881795a752453837566fd6b96ddf7189de1f134e828",
    ),
    (
        "rationale",
        "289879ff39e1538ceae371daa46ba5a1e46e5757eb18fc17f3e645f6d53a8401",
    ),
    (
        "rationale --json",
        "cea08891f8ae184c8f08fbc7335cf374bdd89249bdee34deadfd73f2e6ed0661",
    ),
    (
        "rationale --symbol type_scoped",
        "289879ff39e1538ceae371daa46ba5a1e46e5757eb18fc17f3e645f6d53a8401",
    ),
    (
        "rationale --file test_resolver --json",
        "cea08891f8ae184c8f08fbc7335cf374bdd89249bdee34deadfd73f2e6ed0661",
    ),
    (
        "viz",
        "660eeefe9fde0adf126abab3b75dd0585e572bb7d0dd07368e875cb5c225559d",
    ),
    (
        "viz --symbol resolve_store",
        "9b478a79b2aa033e38abc3ac73385f19dba74c970d888d74f2981a24780a2ec8",
    ),
    (
        "viz --embed --symbol resolve_store",
        "aa6055c8ca06f0d1ebb7252f177297c12df0c7e4bff1edf048d6d5dfb9989b86",
    ),
    (
        "viz --scope deps",
        "c7be8e74bf4b9e64da3840297740dab5d8629af5259aeeaf9f3847511074c807",
    ),
    (
        "viz --scope repo --repo corpus",
        "04121102c4abf916d9d2d38624951935e0a1339372a1ef716fa17cf43535b667",
    ),
    (
        "viz --scope module --module src/cairn/graph --format dot",
        "8969a572c904c91b43c39b2f0f258014fbff894d6cf1af3144d2cd8130fdf76f",
    ),
    (
        "viz --scope impact --symbol resolve_store --depth 2 --format json",
        "f03516a3e47481f5023a2a42e2628ca75abe3e8b76aa43e784ced964e581503f",
    ),
    (
        "impact --diff",
        "236dd4d0310fb9be73afe7f0d026203179e39910ed006f4f8c8c491ed4a9fad9",
    ),
    (
        "impact --diff --format markdown",
        "3d85d9e2d767854aa7e892ac9ce6f7dae902d6073d1e5c034fe59b76423c2a79",
    ),
    (
        "impact --diff --format mermaid",
        "65173f498a3cfe73d7feeb7a8365c1b01cc8a6fe0acb7f8dd49997ecbc61a242",
    ),
    (
        "impact --diff --format json",
        "b360ba1f21789f14dfdd11ec8c56cdd7df27308be35c247cf4a0c7a7b4c26c08",
    ),
    (
        "impact --diff --base origin/main",
        "e57fa0f3db90574a45556dd336fc2d2e252f010d97f73f94201124a461281bcb",
    ),
    (
        "embed --limit 5",
        "641911953c7e8a64f454ec0321ee6835d31c2b5070292b24fe96c37be20290e4",
    ),
    (
        "validate",
        "d189ee5d14454fc8a7e3f5af27c9651d3af6c7449b1084834926187c787b641b",
    ),
    (
        "validate-paths",
        "75f6569452d220b860dae689fdf9ae6266c8075c1b9d9b97f0703e2d8a2c3869",
    ),
    (
        "verify compass/golden-capture",
        "a06431a7465e91cd1a93a358d346d347597048a2f69c25ba9a27213c0d948b13",
    ),
    (
        "verify compass/golden-pass",
        "84f65b85278d01171ff7a4f3b663d8b9693eaf9d2880aeac2faa7b3ce3290e7e",
    ),
    (
        "verify no/such/concept",
        "562dff51e6aad3c822f3cdf81b69ee791ecb6504ce2393a4d0788317f7502832",
    ),
    (
        "knowledge rebuild",
        "01c78090ff4d7d7fc31c04af7d56717332e2ab00a04d6bd356722dcb0762b71d",
    ),
    (
        "knowledge embed",
        "8e07c4b6618485fb0dddfdaf0be881f716ae7e4d7110528f3deac2be0285338c",
    ),
    (
        "skill generate src/cairn/graph",
        "a113ca9e1d9759c17b52add0f77172a627acc945c58d3eccd39e45195ac7d8dd",
    ),
    (
        "skill generate rust/crates/cairn-build/src/config.rs",
        "cb481fee5d60e14049ba27efef529dd2b9ea783b8285e28f40db5e8368fa93b5",
    ),
    (
        "knowledge workflow sync",
        "382f0a63bdcc732888bc5c6da3d360984af8fc7ba730fe6cec8d9ab6066f8aa5",
    ),
    (
        "knowledge workflow sync x --all",
        "f8d249a5364fdec377b30862c3467ddc92596d9bb39df4aaf3d03f7888e7a881",
    ),
    (
        "knowledge workflow sync --dry-run --all",
        "5b00b27de79178849ae4ab02ab5a94537586bed32324980ad577f5d12a21ad22",
    ),
    (
        "knowledge workflow sync --dry-run golden capture workflow",
        "ffb5886ddd26997116fd77c8a969f415219bbbbb66ce44fe26ad95ec4246b9fb",
    ),
    (
        "knowledge workflow sync --dry-run no-such-workflow",
        "a33d81382c7c91967de0f7b8d8a7f58c53795c393848a2c8a4783a40d37d94f1",
    ),
    (
        "knowledge workflow sync --all",
        "09430b81b549ea5e8fe9c11f571041e1dc367f8496e58d281c2a46b6cae98669",
    ),
    (
        "knowledge workflow sync golden sync workflow",
        "7eac2f442627e9e6c378ca9287b9788ef062a0b9426cd4e652aa6bbe92e72669",
    ),
    (
        "knowledge workflow sync golden capture workflow",
        "511fba9f6ba775871f590ac84b73b08715c3c0396ef943ceb15abc70d62d6629",
    ),
    (
        "knowledge workflow sync no-such-workflow",
        "a33d81382c7c91967de0f7b8d8a7f58c53795c393848a2c8a4783a40d37d94f1",
    ),
    (
        "memory reflect",
        "a803e241aed69f10b2d438e616879815d0f0cc2b82cdde404f20b3d1e88fae2a",
    ),
    (
        "memory evolve memory/tribal/golden-evolve-me --body Revised body citing `resolve_store`.",
        "9d1faf960c4fc338f7bd08e3876c97d6b953622bbf1d1416f8a0345e99590e3c",
    ),
    (
        "memory evolve no/such/memory",
        "e360a809dc1515ccde99f49f3ee3550a1a35d719bed332366a0a1e294d72b2ac",
    ),
    (
        r#"memory capture --session-transcript [{"role": "user", "content": "learned to run the golden capture"}]"#,
        "2886a7d16643b009c785dd6003f23e91342c1183618a2857d10c4888860fba09",
    ),
    (
        "memory capture --session-transcript-stdin",
        "2886a7d16643b009c785dd6003f23e91342c1183618a2857d10c4888860fba09",
    ),
    (
        "memory embed",
        "6e1d1f0b871d36ec352712860a3003b88086ae8f0387700275f12fb5b279c92f",
    ),
    (
        "memory batch-critic",
        "292002b49f0981a3adfb2a2f8e446a1565050d85d33d5ddc6525207a4c2e7c1e",
    ),
    (
        "memory consolidate",
        "f48ae677c5c7e3412786e884a698502b4247823b654465a2bcc86824d08f369c",
    ),
    (
        "context src/cairn/paths.py",
        "27fb84c59d9626056a553305522a4d2d44566443bd5380204588a43c202bbee9",
    ),
    (
        "context rust/crates/cairn-build/src/builder.rs",
        "c5d5f6a1469e7e0b908b96d75ca89807fd2baf3089d50c96dd1c543794f54a39",
    ),
    (
        "hooks install --workspace <STORE_HOME>/hooks-ws",
        "0bd0e0017a5502e0cbbb345cce688922a46417e3d067a0682c94d6e369d4ef38",
    ),
    (
        "hooks uninstall --workspace <STORE_HOME>/hooks-ws",
        "94c9a779fc97f9b06ef69f393215e664fcd722f888ab9f267a2ab106c2352916",
    ),
    (
        "hooks install --workspace <STORE_HOME>/hooks-ws/empty",
        "37c30b3bd58776218d3f94c5fed4505bc612ebef9d72054c175f302efc8a18ca",
    ),
    (
        "status --knowledge <STORE_HOME>/empty-knowledge",
        "09679a7caf5f704f1cbab5ff02d7b569956d3f61586aa27ec4ace1ede54e2a13",
    ),
    (
        "report --db <STORE_HOME>/missing.kg",
        "e7f16274a8484714c4eb170ed2028aae09e2187ffbcbf3c0420cd7d9195c4e27",
    ),
    (
        "uninstall --dry-run --graph-only",
        "75d7abe7be8328dcb3099c00600e4ca05ef274650c5c268acaaaaa5385b453f8",
    ),
    (
        "sync --workspace <WORKSPACE> --no-decay",
        "262111ca0ca0eaf0e2290b8549ee86786715d367b10920696d2f826f64e54666",
    ),
    (
        "knowledge import --staged --dir <STORE_HOME>/fed",
        "b8ebd69340392a61d6c6b9483169170b343e15a10c1a2786372321362e336297",
    ),
    (
        "knowledge import --staged --dir <STORE_HOME>/fed --ingest",
        "4bb5016081aac6f0e2933507024760574d8d6a8a15960247c645881fe62427fb",
    ),
    (
        "knowledge export --out <STORE_HOME>/export/bundle.tar.gz",
        "9b7a6ac1ed08204039d806193c1d6aef5cce5d93128100a98e9001e608541a38",
    ),
    (
        "config --help",
        "6101db1fb89518b3f7dc6c5179f2f47266060c5a33a3adcde46c0d94981b4797",
    ),
    (
        "def --help",
        "3209ea46d23d191b4b8b798d80b4cd7ead2a585f88a3e294a3fa179579ba93a4",
    ),
    (
        "callers --help",
        "d1555c5fbc62bb84d53a340b4134d3bf1f31976e8e134d8a9e475b73e73f49ce",
    ),
    (
        "callees --help",
        "8c26b3b16c040d1a2cd7be439a8e3a200515abf1c5fdf5cf92969a843c86d503",
    ),
    (
        "impact --help",
        "af424c7f58eeb60b5e1c90cd53679026ac26b4a6f19b9d4e23318e2d0e1e4722",
    ),
    (
        "deps --help",
        "059b79ed7fe416070570c83cb40736e40d60b0cf914047a10f255288005ff134",
    ),
    (
        "tree --help",
        "78c7632f8216940fe47e066114d8996434be297444430625d15c522beb140e47",
    ),
    (
        "status --help",
        "b9d69a9d4ce88d43059bcb54f87e2bf5dbf887ef237937d3daccf9162cff28b3",
    ),
    (
        "version --help",
        "1eb6ad9beb73ee241dd310aa66a9c207a5df56ccf101f4fa31f73c089fd72223",
    ),
    (
        "metrics --help",
        "e6950c4c5c81b30858411066c5b049a3547432fbbb8a950bcf7f5b3d08ce7ff0",
    ),
    (
        "sync --help",
        "74d0cebce369252115d7ac8d0c18c99871c698e0e46ae10903b9538316632348",
    ),
    (
        "grep --help",
        "b1680875f4c309537861e405b0cca6500bb8e358d9904a22a7d6000fd68f2533",
    ),
    (
        "map --help",
        "62054fb3b263aa022f77b3a5028a5616dfddf80f92277818e23effd242822bed",
    ),
    (
        "rationale --help",
        "f676345a52074a55835ff92c803ea41cdbe4d6a47243050deaeed602b9daf095",
    ),
    (
        "viz --help",
        "20f16f2534c68a1e87d01ca3ebf2ff73ff999c79c733e19b74e0180c6980954b",
    ),
    (
        "embed --help",
        "91a49f2c7ab89dd68db59d333880fbc58b01fedf21baca2d0a8da4d7bb700081",
    ),
    (
        "validate --help",
        "9c3606b7c5fe74ddae4b19f9677810e23bb0843aaa6a01d49c4c4bfa75e2dba2",
    ),
    (
        "validate-paths --help",
        "9db19d0e5cc1070ecf84fcb6681254f83fd3498f7b1ec014654d8d169470dee7",
    ),
    (
        "verify --help",
        "5fa8d156b021a0edf0391b589a14d8deb5be25c4fd30bd8d4ca2c16ede126f87",
    ),
    (
        "skill --help",
        "f3dd0c9fc8fc6aeb186073c5dbec97f441fcdb52a2d7c9656972a06a304d217a",
    ),
    (
        "context --help",
        "4887e6a5ab4fb0a35892435f34577238d5a50478e3d9356ce4d655aa7968806d",
    ),
    (
        "compass",
        "208a9ee221476c87f4efc0e24e0429cee8d03f00b419f7c93f9120fccc4463e7",
    ),
    (
        "compass flow",
        "829a1441c3fb814ba37e7558b29a5f8f5c9923356a21dbe03fe27c1b196c8c0b",
    ),
    (
        "wiki generate --help",
        "f8ef49101c2d1b6e7a295ba6f963d0d0d83b203123fc355a24271b16cbd7fae3",
    ),
    (
        "wiki status --help",
        "54306886bb0833760a128f2b5abc968c8e6f607350014f1a600061cbf02c716f",
    ),
    (
        "wiki retry --help",
        "cbd23df0a80a7c05fdaa7bb07a830561e4846e43b45b71069c5cf5014fe3b1ca",
    ),
    (
        "wiki export",
        "b2fc11b76d634af6e74a85acc8dfb1f32752f8b2a42768becaa58cef393af26f",
    ),
    (
        "wiki enrich",
        "30994c5039d07541e10dd9d8ada8474b53c1a5d914af493154be80209e471cd6",
    ),
    (
        "task",
        "90c705c4af60767da5cd5b593eeab74d80ce24bdb4d3f390e2bebd603f190e15",
    ),
    (
        "dataflow",
        "74ec9cb4ffcb8e6c76279efb1db59c5fe603c0a6fb0625296eb5c8cef5cf6698",
    ),
    (
        "pack",
        "02f9c2f7310c321c61dd873f4aa1ea0f4261a5d5eb2f0870508459527993b9bb",
    ),
    (
        "review --pre-submit --help",
        "2e834d5224386183ceb60fd9c534abd202d43c6faabbe26cd627951a5d229279",
    ),
    (
        "callers --fuzzy",
        "307d203fa5024ad2c77bb4ed0afedc6cb27b1c9e60c52444d75c4b56f7fa9746",
    ),
    (
        "callees --fuzzy",
        "307d203fa5024ad2c77bb4ed0afedc6cb27b1c9e60c52444d75c4b56f7fa9746",
    ),
    (
        "impact --fuzzy",
        "fe20943c79cdb0ce32a59fc9fe06b23b8ed3cd401b38bed1d580858e63ce5d51",
    ),
    (
        "path --fuzzy",
        "fe20943c79cdb0ce32a59fc9fe06b23b8ed3cd401b38bed1d580858e63ce5d51",
    ),
    (
        "blast --fuzzy",
        "3809bb3a48504a29c4ad25d9cced75e073a6ab8ed4cd333c58ff9fd74e711e52",
    ),
    (
        "impact --guard",
        "804b96a77bd4e888704188ebf54414c9f19206f42776bdd806e2af8db9af4e7f",
    ),
    (
        "impact --threshold",
        "863a4c86aee1b434fe2b5f558358ffb671918769cb8a96a0caf8a1ffd2e53e40",
    ),
    (
        "skill generate --polish",
        "87e70063c2bf89c47e653c5bfa040d056f87a0a1ccdd5498fc6ae9d5565a91b2",
    ),
    (
        "build",
        "dbe1d99dec6ec7d1f2e0bd44e5ecfcdd6af3b7af401434c2e8b4617006c104ed",
    ),
    (
        "stats",
        "be79b85e705ae85af08faf16be12b3fdc7504106bcb1c994bf1a7dd7fc444dd0",
    ),
    (
        "blast",
        "3809bb3a48504a29c4ad25d9cced75e073a6ab8ed4cd333c58ff9fd74e711e52",
    ),
    (
        "wiki",
        "ff5068ca2cb72288944f5638268ee0463edfdf952f30bf3b4afd23e075190646",
    ),
    (
        "wiki import",
        "d065602282eb37f0ba50ab07e1260ae1ea2bf34338e21eb016c2e28dd9ca61ea",
    ),
    (
        "wiki show",
        "609adfab974e8cdd107fcd8a1380689dd030e3e738ef59cb8661c2fada9bf305",
    ),
    (
        "wiki remove",
        "806b6f7f7f047ee6a1860c4671b2d85b42f6bf102e093d83903fc7ff2bbbe14d",
    ),
    (
        "knowledge ingest",
        "43bc09a999e43791f5cf3cb1089d7a2530c5a84abc5da6040e04caf1cf8ad9c0",
    ),
];

fn recorded_cases() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../rust/golden/cli/cases.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    let payload: Value =
        serde_json::from_str(&text).unwrap_or_else(|err| panic!("parse {}: {err}", path.display()));
    payload["cases"].as_array().cloned().unwrap_or_default()
}

fn field<'a>(case: &'a Value, key: &str) -> &'a str {
    case[key].as_str().unwrap_or_default()
}

fn fingerprint(case: &Value) -> String {
    let exit = case["exit"].as_i64().unwrap_or(i64::MIN);
    let digest = Sha256::digest(format!(
        "{exit}\0{}\0{}",
        field(case, "stdout"),
        field(case, "stderr")
    ));
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn runs_removed_command(label: &str) -> bool {
    REMOVED_COMMANDS
        .iter()
        .any(|cmd| label == *cmd || label.starts_with(&format!("{cmd} ")))
}

/// Subcommands a help case may no longer list.
fn removed_listings(label: &str) -> &'static [&'static str] {
    match label {
        "--help" => &["semantic", "federated-search", "ask"],
        "knowledge --help" | "memory --help" => &["search"],
        _ => &[],
    }
}

#[test]
fn only_the_named_cli_replay_cases_were_re_recorded() {
    let cases = recorded_cases();
    let recorded: BTreeMap<&str, &Value> = cases
        .iter()
        .map(|case| (field(case, "label"), case))
        .collect();

    let mut problems = Vec::new();
    for (label, baseline) in BASELINE_KEPT {
        match recorded.get(label) {
            None => problems.push(format!("kept case {label:?} is missing")),
            Some(case) if fingerprint(case) != *baseline => {
                problems.push(format!(
                    "kept case {label:?} differs from its recorded hash"
                ));
            }
            Some(_) => {}
        }
    }
    for label in recorded.keys() {
        let kept = BASELINE_KEPT.iter().any(|(kept, _)| kept == label);
        let new_search = label.starts_with("search ") && *label != "search --help";
        if runs_removed_command(label) {
            problems.push(format!("case {label:?} runs a removed command"));
        } else if !kept && !new_search && !RE_RECORDED.contains(label) {
            problems.push(format!("case {label:?} is neither kept nor a search case"));
        }
    }

    let removed_name = Regex::new(
        r"\b(search_symbols|semantic_search|federated_search|ask_compass|search_knowledge|wiki_search|knowledge_search|recall_memory)\b|\bcairn (semantic|federated-search|ask|knowledge search|wiki search|memory search)\b",
    )
    .unwrap_or_else(|err| panic!("{err}"));
    for label in RE_RECORDED {
        let Some(case) = recorded.get(label) else {
            problems.push(format!("re-recorded case {label:?} is missing"));
            continue;
        };
        let output = format!("{}\n{}", field(case, "stdout"), field(case, "stderr"));
        if let Some(hit) = removed_name.find(&output) {
            problems.push(format!("{label:?} names {:?}", hit.as_str()));
        }
        for sub in removed_listings(label) {
            let listing = Regex::new(&format!(r"(?m)^  {}\s", regex::escape(sub)))
                .unwrap_or_else(|err| panic!("{err}"));
            if listing.is_match(&output) {
                problems.push(format!("{label:?} still lists the {sub:?} subcommand"));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

const REMOVED_TOOLS: [&str; 8] = [
    "search_symbols",
    "semantic_search",
    "federated_search",
    "ask_compass",
    "search_knowledge",
    "wiki_search",
    "knowledge_search",
    "recall_memory",
];

/// FR-015's excluded paths; a trailing `/` excludes a whole folder.
const EXCLUDED_PATHS: [&str; 9] = [
    "CHANGELOG.md",
    "docs/ingest-query-model.md",
    "brainstorms/",
    "specs/",
    "docs/adr/",
    "rust/golden/stores/",
    "rust/golden/dump/",
    "rust/golden/search/",
    "rust/crates/cairn-cli/src/agent_install/testdata/",
];

const FROZEN_CORPORA: &str = "rust/golden/stores/";
const CLI_GOLDEN_CASES: &str = "rust/golden/cli/cases.json";
const CLI_GOLDEN_COMMANDS: &str = "rust/crates/xtask/src/cli_golden.rs";
const THIS_TEST: &str = "rust/crates/cairn-cli/tests/search_removal.rs";

/// Tests asserting a removed name is refused, as (file, test function).
const REJECTION_TESTS: [(&str, &str); 2] = [
    (
        "rust/crates/cairn-daemon/tests/search_mcp.rs",
        "record_path_accepts_search_and_explore_and_refuses_other_tools",
    ),
    (
        "rust/crates/cairn-daemon/tests/search_mcp.rs",
        "mcp_lists_exactly_eighteen_tools_and_refuses_removed_ones",
    ),
];

/// Markers of a line holding the route cache's legacy path-tool key (FR-013).
const LEGACY_KEY_MARKERS: [&str; 3] = [
    "LEGACY_SEARCH_TOOL",
    "path_tool: semantic_search",
    "legacy `semantic_search`",
];

const MCP_TOOL_COUNT: &str = "18";

const CLI_OPTIONS: [&str; 13] = [
    "--mode",
    "--scope",
    "--limit",
    "--threshold",
    "--no-cache",
    "--include-callers",
    "--kind",
    "--tier",
    "--as-of",
    "--include-superseded",
    "--json",
    "--db",
    "--knowledge",
];

const MCP_PARAMETERS: [&str; 11] = [
    "query",
    "mode",
    "scope",
    "limit",
    "threshold",
    "cache",
    "include_callers",
    "kind",
    "tier",
    "as_of",
    "include_superseded",
];

/// A removed tool, bare or client-qualified (`mcp__cairn__NAME`), or a removed
/// command phrase, possibly wrapped across lines.
fn removed_names() -> Regex {
    let commands: Vec<String> = REMOVED_COMMANDS
        .iter()
        .map(|cmd| regex::escape(cmd).replace(' ', r"\s+"))
        .collect();
    Regex::new(&format!(
        r"\b(?:mcp__[a-z0-9-]+__)?(?:{})\b|\bcairn\s+(?:{})\b",
        REMOVED_TOOLS.join("|"),
        commands.join("|")
    ))
    .unwrap_or_else(|err| panic!("{err}"))
}

fn repo_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    root.canonicalize()
        .unwrap_or_else(|err| panic!("{}: {err}", root.display()))
}

/// Every tracked or untracked, non-ignored file under `root` that reads as
/// text, keyed by its repository path; binary files are left out.
fn repo_text_files(root: &Path) -> Vec<(String, String)> {
    let listed = Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(root)
        .output()
        .unwrap_or_else(|err| panic!("git ls-files: {err}"));
    assert!(
        listed.status.success(),
        "git ls-files: {}",
        String::from_utf8_lossy(&listed.stderr)
    );
    String::from_utf8_lossy(&listed.stdout)
        .split('\0')
        .filter(|path| !path.is_empty())
        .filter_map(|path| {
            let bytes = std::fs::read(root.join(path)).ok()?;
            let text = String::from_utf8(bytes)
                .ok()
                .filter(|text| !text.contains('\0'))?;
            Some((path.to_string(), text))
        })
        .collect()
}

fn excluded(path: &str) -> bool {
    EXCLUDED_PATHS
        .iter()
        .any(|excluded| match excluded.strip_suffix('/') {
            Some(folder) => path.starts_with(&format!("{folder}/")),
            None => path == *excluded,
        })
}

fn line_number(text: &str, offset: usize) -> usize {
    text[..offset].matches('\n').count() + 1
}

fn line_at(text: &str, offset: usize) -> &str {
    let start = text[..offset].rfind('\n').map_or(0, |at| at + 1);
    let end = text[offset..]
        .find('\n')
        .map_or(text.len(), |at| offset + at);
    &text[start..end]
}

/// The span of the top-level function `name`, up to its closing brace.
fn function_span(text: &str, name: &str) -> Option<Range<usize>> {
    let start = text.find(&format!("fn {name}("))?;
    let end = text[start..]
        .find("\n}\n")
        .map_or(text.len(), |len| start + len);
    Some(start..end)
}

fn is_kept_case(label: &str) -> bool {
    BASELINE_KEPT.iter().any(|(kept, _)| *kept == label)
}

/// The label of a `cli_golden.rs` command line such as `&["callees", "--json", "NAME"],`.
fn command_label(line: &str) -> Option<String> {
    let args = line.trim().strip_prefix("&[")?.strip_suffix("],")?;
    Some(
        args.split(", ")
            .map(|arg| arg.trim_matches('"'))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Removed names in the CLI golden cases: a kept case this change does not
/// record may show a name only where the frozen corpora hold it.
fn cli_case_findings(text: &str, removed: &Regex, corpus: &BTreeSet<&str>) -> Vec<String> {
    let payload: Value =
        serde_json::from_str(text).unwrap_or_else(|err| panic!("parse {CLI_GOLDEN_CASES}: {err}"));
    let mut findings = Vec::new();
    for case in payload["cases"].as_array().map_or(&[][..], Vec::as_slice) {
        let label = field(case, "label");
        let frozen = is_kept_case(label);
        for key in ["label", "stdout", "stderr"] {
            for hit in removed.find_iter(field(case, key)) {
                if !(frozen && corpus.contains(hit.as_str())) {
                    findings.push(format!(
                        "{CLI_GOLDEN_CASES} case {label:?} {key}: names {:?}",
                        hit.as_str()
                    ));
                }
            }
        }
    }
    let mut header = payload.as_object().cloned().unwrap_or_default();
    header.remove("cases");
    // Refresh stamps are keyed by case label, and each label is checked with its case above.
    if let Some(stamps) = header
        .get_mut("capture")
        .and_then(|capture| capture.get_mut("refreshed"))
        .and_then(Value::as_object_mut)
    {
        stamps.retain(|label, _| !is_kept_case(label));
    }
    for (key, value) in &header {
        for hit in removed.find_iter(&value.to_string()) {
            findings.push(format!(
                "{CLI_GOLDEN_CASES} {key}: names {:?}",
                hit.as_str()
            ));
        }
    }
    findings
}

#[test]
fn removed_commands_no_longer_exist() {
    let fx = Fixture::new("removed-commands");
    fx.build();
    let ws = fx.ws.to_str().expect("utf8 ws");
    let env = [("CAIRN_WORKSPACE", ws), ("CAIRN_DB", fx.db.as_str())];
    for command in REMOVED_COMMANDS {
        let mut args: Vec<&str> = command.split(' ').collect();
        let unknown = args[args.len() - 1];
        args.push("store path");
        let run = run_cairn(&fx.home, Some(&fx.repo), &env, &args, None);
        assert_eq!(run.code, Some(2), "cairn {command}: {}", run.report());
        assert!(
            run.stdout.is_empty(),
            "cairn {command} printed a result: {}",
            run.report()
        );
        // Every form of `wiki` answers with the line of the old name.
        let refusal = if command.starts_with("wiki ") {
            "'cairn wiki' was removed; use 'cairn knowledge'.".to_string()
        } else {
            format!("unrecognized subcommand '{unknown}'")
        };
        assert!(
            run.stderr.contains(&refusal),
            "cairn {command}: {}",
            run.report()
        );
    }
}

#[test]
fn no_file_names_a_removed_search_command_or_tool() {
    let root = repo_root();
    let files = repo_text_files(&root);
    let removed = removed_names();
    let corpus: BTreeSet<&str> = files
        .iter()
        .filter(|(path, _)| path.starts_with(FROZEN_CORPORA))
        .flat_map(|(_, text)| removed.find_iter(text).map(|hit| hit.as_str()))
        .collect();
    let tool_count =
        Regex::new(r"(?i)\b(\d+)\s+(?:mcp\s+)?tools\b").unwrap_or_else(|err| panic!("{err}"));

    let mut problems = Vec::new();
    for (path, text) in &files {
        if excluded(path) || path == THIS_TEST {
            continue;
        }
        if path == CLI_GOLDEN_CASES {
            problems.extend(cli_case_findings(text, &removed, &corpus));
        } else {
            let rejection_tests: Vec<Range<usize>> = REJECTION_TESTS
                .iter()
                .filter(|(file, _)| file == path)
                .filter_map(|(_, name)| function_span(text, name))
                .collect();
            for hit in removed.find_iter(text) {
                let line = line_at(text, hit.start());
                let refused = rejection_tests
                    .iter()
                    .any(|span| span.contains(&hit.start()));
                let legacy_key = hit.as_str() == "semantic_search"
                    && LEGACY_KEY_MARKERS
                        .iter()
                        .any(|marker| line.contains(marker));
                let kept_case_argument = path == CLI_GOLDEN_COMMANDS
                    && command_label(line).is_some_and(|label| is_kept_case(&label))
                    && corpus.contains(hit.as_str());
                if !(refused || legacy_key || kept_case_argument) {
                    problems.push(format!(
                        "{path}:{}: names {:?}",
                        line_number(text, hit.start()),
                        hit.as_str()
                    ));
                }
            }
        }
        for count in tool_count.captures_iter(text) {
            let statement = count.get(0).expect("whole match");
            if text[statement.end()..].starts_with('/') || &count[1] == MCP_TOOL_COUNT {
                continue;
            }
            problems.push(format!(
                "{path}:{}: states {:?}",
                line_number(text, statement.start()),
                statement.as_str()
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// The part of a Markdown `doc` under the heading line `heading`, up to the
/// next heading of the same or a higher level outside fenced code.
fn doc_section<'a>(doc: &'a str, heading: &str) -> Option<&'a str> {
    let level = heading.chars().take_while(|c| *c == '#').count();
    let mut begin = None;
    let mut fenced = false;
    let mut offset = 0;
    for line in doc.split_inclusive('\n') {
        let text = line.trim_end();
        if text.starts_with("```") {
            fenced = !fenced;
        } else if !fenced {
            let depth = text.chars().take_while(|c| *c == '#').count();
            let is_heading = depth > 0 && text[depth..].starts_with(' ');
            match begin {
                None if text == heading => begin = Some(offset + line.len()),
                Some(start) if is_heading && depth <= level => return Some(&doc[start..offset]),
                _ => {}
            }
        }
        offset += line.len();
    }
    begin.map(|start| &doc[start..])
}

/// True when a table row in `section` opens with `name` as its code span.
fn documented(section: &str, name: &str) -> bool {
    Regex::new(&format!(r"(?m)^\|\s*`{}[` ]", regex::escape(name)))
        .unwrap_or_else(|err| panic!("{err}"))
        .is_match(section)
}

#[test]
fn references_document_search_with_every_option() {
    let root = repo_root();
    let mut problems = Vec::new();
    for (doc, heading, names) in [
        (
            "docs/cli-reference.md",
            "### `cairn search`",
            &CLI_OPTIONS[..],
        ),
        ("README.md", "### `cairn search`", &CLI_OPTIONS[..]),
        ("docs/mcp-tools.md", "## Search", &MCP_PARAMETERS[..]),
        ("README.md", "## MCP Tools", &MCP_PARAMETERS[..]),
    ] {
        let text = std::fs::read_to_string(root.join(doc))
            .unwrap_or_else(|err| panic!("read {doc}: {err}"));
        let Some(section) = doc_section(&text, heading) else {
            problems.push(format!("{doc} has no {heading:?} section"));
            continue;
        };
        for name in names {
            if !documented(section, name) {
                problems.push(format!("{doc} {heading:?} does not document `{name}`"));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The routing instructions a keyless daemon over `fx`'s store sends in its
/// `initialize` reply.
fn mcp_instructions(fx: &Fixture) -> String {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let mut config = DaemonConfig::for_store(PathBuf::from(&fx.db));
    config.workspace = fx.ws.clone();
    config.api_key = None;
    let (addr, handle) = runtime
        .block_on(serve_config(
            config,
            "127.0.0.1:0".parse().expect("bind addr"),
        ))
        .expect("serve");
    let reply = initialize_reply(addr);
    handle.stop();
    reply["result"]["instructions"]
        .as_str()
        .unwrap_or_else(|| panic!("no instructions in {reply}"))
        .to_string()
}

fn initialize_reply(addr: SocketAddr) -> Value {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-03-26",
        "capabilities": {},
        "clientInfo": {"name": "search-removal", "version": "0"}
    }})
    .to_string();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nConnection: close\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream.write_all(request.as_bytes()).expect("send");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).expect("receive");
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("HTTP response");
    let head = String::from_utf8_lossy(&response[..split]).to_lowercase();
    let mut payload = response[split + 4..].to_vec();
    if head.contains("transfer-encoding: chunked") {
        payload = dechunk(&payload);
    }
    let payload = String::from_utf8(payload).expect("utf8 body");
    payload
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .chain(std::iter::once(payload.as_str()))
        .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
        .find(|message| message["id"] == 1)
        .unwrap_or_else(|| panic!("no initialize reply in {payload:?}"))
}

fn dechunk(mut rest: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    while let Some(eol) = rest.windows(2).position(|window| window == b"\r\n") {
        let size = std::str::from_utf8(&rest[..eol]).expect("chunk size");
        let size = usize::from_str_radix(size.trim(), 16).expect("hex chunk size");
        if size == 0 {
            break;
        }
        let chunk = &rest[eol + 2..];
        body.extend_from_slice(&chunk[..size]);
        rest = &chunk[size + 2..];
    }
    body
}

#[test]
fn help_hints_and_mcp_instructions_point_to_search() {
    let removed = removed_names();
    let names_search = Regex::new(r"\bsearch\b").unwrap_or_else(|err| panic!("{err}"));
    let fx = Fixture::new("search-pointers");
    fx.build();
    let ws = fx.ws.to_str().expect("utf8 ws");
    let env = [("CAIRN_WORKSPACE", ws), ("CAIRN_DB", fx.db.as_str())];
    let cairn = |args: &[&str], stdin: Option<&str>| -> Run {
        run_cairn(&fx.home, Some(&fx.repo), &env, args, stdin)
    };

    let help = cairn(&["--help"], None);
    assert!(help.ok(), "{}", help.report());
    let lists_search = Regex::new(r"(?m)^\s+search\s+\S").unwrap_or_else(|err| panic!("{err}"));
    assert!(lists_search.is_match(&help.stdout), "{}", help.stdout);

    let grep =
        json!({"tool_name": "Grep", "tool_input": {"pattern": "where order totals are computed"}})
            .to_string();
    let hook = cairn(&["hooks", "run", "pre_search"], Some(&grep));
    assert!(hook.ok(), "{}", hook.report());
    let hook_reply: Value = serde_json::from_str(hook.stdout.trim())
        .unwrap_or_else(|err| panic!("hook output ({err}): {}", hook.report()));
    let hint = hook_reply["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_else(|| panic!("no hint: {hook_reply}"))
        .to_string();
    assert!(
        hint.contains("`cairn search \"") && hint.contains("(MCP: search)"),
        "{hint}"
    );

    let tribal = fx.ws.join(".knowledge/memory/tribal");
    std::fs::create_dir_all(&tribal).expect("tribal dir");
    let memory = tribal.join("old-decision.md");
    std::fs::write(&memory, "# old decision\n").expect("memory");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&memory)
        .expect("open memory")
        .set_modified(SystemTime::now() - Duration::from_secs(60 * 86400))
        .expect("age memory");
    let doctor = cairn(&["doctor", "--json", "--db", &fx.db], None);
    let report: Value = serde_json::from_str(&doctor.stdout)
        .unwrap_or_else(|err| panic!("doctor json ({err}): {}", doctor.report()));
    let checks = report["checks"].as_array().map_or(&[][..], Vec::as_slice);
    let memory_hint = checks
        .iter()
        .find(|check| check["name"] == "memory_staleness")
        .and_then(|check| check["hint"].as_str())
        .unwrap_or_else(|| panic!("no memory_staleness hint: {report}"));
    assert!(names_search.is_match(memory_hint), "{memory_hint}");
    let doctor_hints: Vec<&str> = checks
        .iter()
        .filter_map(|check| check["hint"].as_str())
        .collect();
    let doctor_text = cairn(&["doctor", "--db", &fx.db], None);

    let instructions = mcp_instructions(&fx);
    assert!(
        instructions
            .lines()
            .any(|line| line.contains("meaning") && line.ends_with(": search")),
        "{instructions}"
    );

    let mut problems = Vec::new();
    for (surface, text) in [
        ("cairn --help", help.combined()),
        ("the pre_search hint", hint),
        ("cairn doctor --json hints", doctor_hints.join("\n")),
        ("cairn doctor", doctor_text.combined()),
        ("the MCP routing instructions", instructions),
    ] {
        for hit in removed.find_iter(&text) {
            problems.push(format!("{surface} names {:?}", hit.as_str()));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Every regular file under `dir`; symlinks are not followed.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if meta.is_dir() {
            files.extend(files_under(&path));
        } else if meta.is_file() {
            files.push(path);
        }
    }
    files
}

#[test]
fn install_agents_refresh_rewrites_removed_names() {
    let fx = Fixture::new("agents-refresh");
    let ws = fx.ws.to_str().expect("utf8 ws");
    let cairn =
        |args: &[&str]| run_cairn(&fx.home, Some(&fx.ws), &[] as &[(&str, &str)], args, None);
    let install = cairn(&[
        "install-agents",
        "--client",
        "claude",
        "--scope",
        "workspace",
        "--workspace",
        ws,
        "-y",
    ]);
    assert!(install.ok(), "{}", install.report());

    // Simulate an older install: each file names the removed tools and
    // commands, and the manifest records it as cairn-written and unedited.
    let manifest_path = fx.ws.join(".agents/.cairn-manifest.json");
    let mut manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest_path).expect("read manifest"))
            .expect("parse manifest");
    let recorded: Vec<String> = manifest["files"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, entry)| entry["sha256"].is_string())
        .map(|(key, _)| key.clone())
        .collect();
    assert!(!recorded.is_empty(), "{manifest}");
    let legacy_lines = format!(
        "\nRoute through {}; from a shell run `cairn {}`.\n",
        REMOVED_TOOLS
            .map(|tool| format!("mcp__cairn__{tool}"))
            .join(", "),
        REMOVED_COMMANDS.join("`, `cairn ")
    );
    let mut fresh = BTreeMap::new();
    for key in &recorded {
        let path = fx.ws.join(key);
        let body = std::fs::read_to_string(&path).expect("installed file");
        let old = format!("{body}{legacy_lines}");
        std::fs::write(&path, &old).expect("pre-change file");
        manifest["files"][key]["sha256"] = json!(hex_sha256(old.as_bytes()));
        fresh.insert(key.clone(), body);
    }
    std::fs::write(&manifest_path, manifest.to_string()).expect("pre-change manifest");
    let retired = fx.ws.join(".claude/agents/knowledge-steward.md");
    let retired_body = std::fs::read_to_string(repo_root().join(
        "rust/crates/cairn-cli/src/agent_install/testdata/pre_manifest/knowledge-steward.md",
    ))
    .expect("pre-change agent");
    assert!(removed_names().is_match(&retired_body));
    std::fs::write(&retired, retired_body).expect("retired agent");

    let refresh = cairn(&["install-agents", "--refresh", "--workspace", ws]);
    assert!(refresh.ok(), "{}", refresh.report());

    let mut problems = Vec::new();
    for (key, body) in &fresh {
        let now = std::fs::read_to_string(fx.ws.join(key)).unwrap_or_default();
        if now != *body {
            problems.push(format!("{key} was not rewritten"));
        }
    }
    if retired.exists() {
        problems.push("the retired knowledge-steward agent is still installed".to_string());
    }
    let skill = std::fs::read_to_string(fx.ws.join(".agents/skills/cairn/SKILL.md"))
        .expect("refreshed skill");
    if !Regex::new(r"\bsearch\b")
        .unwrap_or_else(|err| panic!("{err}"))
        .is_match(&skill)
    {
        problems.push("the refreshed skill does not name search".to_string());
    }
    let removed = removed_names();
    for path in files_under(&fx.ws) {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        for hit in removed.find_iter(&text) {
            problems.push(format!("{} names {:?}", path.display(), hit.as_str()));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
