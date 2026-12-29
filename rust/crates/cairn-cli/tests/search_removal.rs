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
const RE_RECORDED: [&str; 7] = [
    "--help",
    "search --help",
    "knowledge --help",
    "memory --help",
    "wiki --help",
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
        "deps --json cairn",
        "2c5fcf859851cdbe3cf4f32b296d89e0be988d0efa0a4c4c966fec29065422c4",
    ),
    (
        "tree cairn",
        "a2079b5235f27069e94a5038f095e0c176a3636d88412acc143084713f4387ef",
    ),
    (
        "pack --json --task parse dispatch --budget 512",
        "20692dc1d9169917176f5cc275c74eee50c1223cec0171c5723601f8566c7a8a",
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
        "compass list",
        "3b8ae6b15cc359385b7a73620d3e4f4055623953b6c936970770ac7efacce2b5",
    ),
    (
        "task list",
        "4a3d708d3080472354941188cef9ee2c2883ace1d134044a51503655176d550d",
    ),
    (
        "task list --status pending",
        "157d10df048f65b614e5f6d1be45944d04b2843412c3f634363a265cc80af89d",
    ),
    (
        "task list --status failed",
        "c206b47a13acbe073279c8044283c4e752fa0e06acbff7c9e33daef831b0bd6b",
    ),
    (
        "task show golden-catalog",
        "a10b2e4585886a4d3c31a9edff7c822b5e1e2c8b187ebaa9818d32c90d6ada2c",
    ),
    (
        "task show golden-done",
        "ceb9ab084cfe3c3c1510625fe39767cd54015ab9f6407ffe6b7e0710e4aa2f6a",
    ),
    (
        "task show no-such-task",
        "df4524b07bdfbaff3a5d95c0e5074eb2b158425d5d874e0612cc63c2f34a721c",
    ),
    (
        "task claim golden-claim",
        "136c1244abef038ea2923a3066e421beb63c19c5736954d007c229a7e6375ee3",
    ),
    (
        "task claim golden-claim --as alice",
        "262247e113a232ab76ae420b5c0275441149a2107e5cb5f05e15173d8359e3b1",
    ),
    (
        "task claim no-such-task",
        "fbc8dc7eed7f96e37fcb5222e2e3cafe8a388e589ed463a3ed8f71d0f29981e6",
    ),
    (
        r#"task complete golden-complete --result [{"module": "src/cairn/llm", "title": "Task queue"}]"#,
        "7c67df1777357e2a4162668202c741d598a8d78797f8f348186411bb5c10564c",
    ),
    (
        "task complete golden-revise --result See `no/such/file.py`.",
        "960a227df7f31bba3e8b3b7b42a9b7b6749756fd1ff4e2c6785279a89eec82fa",
    ),
    (
        "task drop golden-drop",
        "1c515a98d903f0709fa3e2dd11509290635d04ef8d8dddb157e22ed74e959322",
    ),
    (
        "wiki generate",
        "5942c93e21763537ef9fdfc3dea55135f8d10612967611a7b0de1aedb4253836",
    ),
    (
        "wiki generate --dry-run",
        "4a61ba4d3862ada8ceed33cfeff500b6201c6c8cc1438282d5f274c9e5d36795",
    ),
    (
        "wiki generate --llm",
        "de5cd1e4b99757b54538e948f414993854dfb883f4d0fa8d13540c17338fe1e6",
    ),
    (
        "wiki generate --llm --dry-run",
        "fa2310d8be8c0e7f6630d00326e7b6afaff51c5df035de791fc0f1c15ca7a20e",
    ),
    (
        "wiki status",
        "1f46171e0b339b99768fefe6f2b146520ccc63b3b78bff84d5c9d277065aec50",
    ),
    (
        "wiki status --repo cairn",
        "1f46171e0b339b99768fefe6f2b146520ccc63b3b78bff84d5c9d277065aec50",
    ),
    (
        "wiki retry",
        "ccc04321c427d6051faca780c37d9e5e86aa6132e4cbb9992a800a199cf04b96",
    ),
    (
        "wiki enrich --all",
        "3c33a6aa0b03383ffdc87be1ce3f9b6a4772332b3782850769d42e9c84b53357",
    ),
    (
        "status",
        "98bb8184b98b07b9112344fb69e7c9af2166070217c56801906ffafebf7ccee3",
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
        "90fea2f338e7519bf1234d0552907f729114219328bfe420b834bac7378961dd",
    ),
    (
        "sync",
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
        "blast",
        "236dd4d0310fb9be73afe7f0d026203179e39910ed006f4f8c8c491ed4a9fad9",
    ),
    (
        "blast --format markdown",
        "3d85d9e2d767854aa7e892ac9ce6f7dae902d6073d1e5c034fe59b76423c2a79",
    ),
    (
        "blast --format mermaid",
        "65173f498a3cfe73d7feeb7a8365c1b01cc8a6fe0acb7f8dd49997ecbc61a242",
    ),
    (
        "blast --format json",
        "b360ba1f21789f14dfdd11ec8c56cdd7df27308be35c247cf4a0c7a7b4c26c08",
    ),
    (
        "blast --base origin/main",
        "e57fa0f3db90574a45556dd336fc2d2e252f010d97f73f94201124a461281bcb",
    ),
    (
        "dataflow lookup A",
        "48d418827478c728311b5f2ec6087ddfa2b70787f957904d2d5a57d28fca6904",
    ),
    (
        "dataflow lookup --json Ae",
        "8bb949cf7dad87a9c0f5cbd290c4d85f5e1dba607c7d1a32aa12bcc588db3dd4",
    ),
    (
        "dataflow lookup no_such_symbol",
        "ee6ac1d852190822908bc0efaa53d391428f468ab5a91dc95c177c924eb0768d",
    ),
    (
        "dataflow build --max-symbols 3",
        "cf4d810b72ea78ac76cd867df0e861a2bacf63fe2ebcfc8a7e7669b30973c0fb",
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
        "f5ee16f1ce55f7e2db291097ecc2550f947afd66fbe62c8eb315ac717581b571",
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
        "2d8e48f1c46d905eb4d10b463e06f256138cca4f7e04cc1733819aa5ab65bc78",
    ),
    (
        "memory capture --session-transcript-stdin",
        "2d8e48f1c46d905eb4d10b463e06f256138cca4f7e04cc1733819aa5ab65bc78",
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
        "compass generate --dry-run src/cairn/graph",
        "72442c0b6f0d5bd82b195faf38b6c5be29b27e2ac34aaed7f15700ea78a0a603",
    ),
    (
        "compass generate --dry-run cairn/graph",
        "72442c0b6f0d5bd82b195faf38b6c5be29b27e2ac34aaed7f15700ea78a0a603",
    ),
    (
        "compass generate src/cairn/graph",
        "6fddf03dcf8449de296f3ecb727fc2c9528e4d1e93781f4df13d79b60d9f96a9",
    ),
    (
        "compass generate --use-llm --dry-run src/cairn/graph",
        "28c695ab70e21a0ce0373b6f9f4307b52e160d6393a3d14460bb110742208223",
    ),
    (
        "compass generate --use-llm src/cairn/graph",
        "3ec164501018f57159dbeba1dc762b9998bcdfffd6f6d767d7b2294d6266bf95",
    ),
    (
        "compass gaps",
        "cd22adf580757c46cdf034ef7ed7b0015f7d1be972dbd634431fb60c0db8787e",
    ),
    (
        "compass flow --dry-run build_pack",
        "a2385e1fad9d8befb3f2afe6c1403308aaad02aa2259e8ff7e22c6d672bef003",
    ),
    (
        "compass flow build_pack",
        "32214103a478ae057d6e8ccc4f3a9b6e124d8bcfc652dca044081a124b0062e1",
    ),
    (
        "compass flow --as-workflow --max-steps 5 build_pack",
        "d1af22b3d8797c9b173181e76840410aed7ee0a47dffd23b9474ae35bcd00a9c",
    ),
    (
        "compass flow main",
        "20bfedd82aa1511fe619e19fba7acf112c834efbcf7f9be36fbc338273c0ae5f",
    ),
    (
        "compass flow NoSuchSymbol",
        "54d350db80fcb38c0334b35ab322b9b3ac93b12c87edf37c3cc82bf66947eddf",
    ),
    (
        "compass flow --use-llm --dry-run build_pack",
        "276319129e811032a2835f2668770a0856364da257925b728ecd61de268ca337",
    ),
    (
        "compass flow --use-llm build_pack",
        "a1e2cd9391de80d95cdf871997cb7184b2b7d2022dd0373593693d856eefe286",
    ),
    (
        "compass flow-gaps --min-edges 15",
        "8897739a4feb45f3064147d4f3658234022fd5f767d7b63954409334c6408b14",
    ),
    (
        "compass flow-gaps --generate --dry-run --min-edges 15 --limit 2",
        "c40c0b6f070d0dfdafedef2acae8361a0d11552b5f0cdf768e956a8b173fe1ce",
    ),
    (
        "compass flow-gaps --generate --limit 1 --min-edges 25",
        "4a900c7fd6aad4726dd5ff2085c519f48343d563b27fa5352c59fa5301cf4aa9",
    ),
    (
        "context src/cairn/paths.py",
        "a9aa336dbfda451b9bf98ab8d0b170e4f2a80c7b8cabddbd633929cbeb57e27a",
    ),
    (
        "context rust/crates/cairn-build/src/builder.rs",
        "c5d5f6a1469e7e0b908b96d75ca89807fd2baf3089d50c96dd1c543794f54a39",
    ),
    (
        "review",
        "a6dbaaf0af6cf0115f4bea0b74c285e5184ad50b8df512c899c84989039edf4c",
    ),
    (
        "review --gate",
        "a6dbaaf0af6cf0115f4bea0b74c285e5184ad50b8df512c899c84989039edf4c",
    ),
    (
        "review --base x --pre-submit",
        "083459c4c18f65474f03fd6530bc946ffa418031c5f974d13611d155d1e95038",
    ),
    (
        "review --base main",
        "ee32382ab67e8f3c16ed3235674b4c8c836fca92d6bdddf3d1bfbec9f0049c41",
    ),
    (
        "review --base main --format markdown",
        "fa4c0a74498a4a26a4fa8955e4f7045a9d3d2b3af63c765273a67c1cb9ead029",
    ),
    (
        "review --base origin/main",
        "e57fa0f3db90574a45556dd336fc2d2e252f010d97f73f94201124a461281bcb",
    ),
    (
        "review --pre-submit",
        "b0efbbc43054beee753cd10fab49ea0fe2fabdba420e72d0ba74fe2a0222dbf9",
    ),
    (
        "review --pre-submit --gate",
        "b0efbbc43054beee753cd10fab49ea0fe2fabdba420e72d0ba74fe2a0222dbf9",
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
        "wiki export --dir <STORE_HOME>/export --force",
        "0aea6b5c21e6f82b7f314a75fdbb7aa93ce8334542ca1aa74479eb600a22b55c",
    ),
    (
        "status --knowledge <STORE_HOME>/empty-knowledge",
        "56c66b37ff5a4b413208854b3bc35b9b77e09ac2b1b19e39f437a67b7e305dce",
    ),
    (
        "report --db <STORE_HOME>/missing.kg",
        "fb9c078c2279b25a596073b7c699303015675197b93e4f9619c93e8a0e58d395",
    ),
    (
        "uninstall --dry-run --graph-only",
        "75d7abe7be8328dcb3099c00600e4ca05ef274650c5c268acaaaaa5385b453f8",
    ),
    (
        "sync --workspace <WORKSPACE>",
        "262111ca0ca0eaf0e2290b8549ee86786715d367b10920696d2f826f64e54666",
    ),
    (
        "knowledge ingest --dir <STORE_HOME>/fed",
        "b8ebd69340392a61d6c6b9483169170b343e15a10c1a2786372321362e336297",
    ),
    (
        "knowledge ingest --dir <STORE_HOME>/fed --ingest",
        "4bb5016081aac6f0e2933507024760574d8d6a8a15960247c645881fe62427fb",
    ),
    (
        "knowledge export --out <STORE_HOME>/export/bundle.tar.gz",
        "9b7a6ac1ed08204039d806193c1d6aef5cce5d93128100a98e9001e608541a38",
    ),
    (
        "review --capture-event <STORE_HOME>/events/resolved.json",
        "b1b651fb77e7b63f9b07943753b18d1599f0bcabf9304d0f2c41714eab379944",
    ),
    (
        "review --capture-event <STORE_HOME>/events/open.json",
        "9c2a311059d2dfceaa78ef31196b1a989155eeb8495d1e70c9edb2c3d2e5ee30",
    ),
    (
        "review --capture-event <STORE_HOME>/events/bad-payload.json",
        "dd86fff0812e1f2f1338078790528a4d8dcde53282704c120a967153ae66f8a9",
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
        "7f0e2321189a3f0a7262e60b216cc56d016602e5652cefa68553e7beb626c041",
    ),
    (
        "callees --help",
        "d6acce6fd52c72f82cf452aee24917b1630a0449b84878c8d228d6ba9c270eb3",
    ),
    (
        "impact --help",
        "38c6cd9d2ac49417e15c60eefc44e639a6b65aa5e4be554c187aaaede8f71a4f",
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
        "pack --help",
        "6c6ac8423fe025870c30f0287e0fb43fde401193d6427fed622a677ea8917d42",
    ),
    (
        "compass --help",
        "e6eaf2765a32d435a8e6798a468dd822626f2e0515b321081a66e1a614fe5bbf",
    ),
    (
        "task --help",
        "94275effdb13346bbfdfae8fe61ec92705970a728e91afb1558aafd3284ae5cc",
    ),
    (
        "status --help",
        "7ac5a2dfa34dabe9c79dca262a1beff3c934dd585bb477b673082fc6f2596981",
    ),
    (
        "version --help",
        "1eb6ad9beb73ee241dd310aa66a9c207a5df56ccf101f4fa31f73c089fd72223",
    ),
    (
        "metrics --help",
        "0832ca306a688efc43d92406de8798bd30f3a63122e37ee89568a6e5453ff57b",
    ),
    (
        "sync --help",
        "c00558b13f4e8e973dd3066044ad228b5eb1bd35f2a701b37505adaba009f425",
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
        "blast --help",
        "00b3f42edda6c591c960fdd18a7ab547752adfaf7024960177e46117fd90cb60",
    ),
    (
        "dataflow --help",
        "68b38c8918c28e45bd609d43110e861ee0b0f8c85cb103998152decd8d5879df",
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
        "eaab54f8d34ab43be7e64d6a2ad6c5256eefb0bfff57ea9b7e6e469bcdc26a90",
    ),
    (
        "review --help",
        "17c655a78b051eaf6439f3913e822097e7d505b2a58417a6540551578a470d6c",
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
        "knowledge --help" | "memory --help" | "wiki --help" => &["search"],
        _ => &[],
    }
}

#[test]
fn only_the_seven_named_cli_replay_cases_were_re_recorded() {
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
        "mcp_lists_exactly_nineteen_tools_and_refuses_removed_ones",
    ),
];

/// Markers of a line holding the route cache's legacy path-tool key (FR-013).
const LEGACY_KEY_MARKERS: [&str; 3] = [
    "LEGACY_SEARCH_TOOL",
    "path_tool: semantic_search",
    "legacy `semantic_search`",
];

const MCP_TOOL_COUNT: &str = "19";

const CLI_OPTIONS: [&str; 14] = [
    "--mode",
    "--scope",
    "--all-stores",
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

const MCP_PARAMETERS: [&str; 12] = [
    "query",
    "mode",
    "scope",
    "all_stores",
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
        assert!(
            run.stderr
                .contains(&format!("unrecognized subcommand '{unknown}'")),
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
