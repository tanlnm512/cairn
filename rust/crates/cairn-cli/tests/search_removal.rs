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
        "d2904d0708138b0beceac257dea3408ab302050b49d561c3048f09769255b5d6",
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
        "17e22db870051d011511c3a4210cab03e2246ac915a8309a62324e08a74ac716",
    ),
    (
        "deps --json cairn",
        "7db2a3e72c6916bc3507ee2441c72f98c2fd74f9f3e74643784986fb7309d74e",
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
        "bb82a27548f081e0e435b5f733c11ed3334b585f1569b8bc7d1c9db6985a59d3",
    ),
    (
        "status",
        "7613fcfb17bb2d6dd0cb578b35f89fc4e6aa7d1cdcc645302a808111127006b7",
    ),
    (
        "status --details",
        "ef45951198155b52f21a6619cfd5529042eadf275744f339d3dc40139736b7c5",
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
        "6f57e59d4fa2c8ffbf21a4b06b709a8b5a190c7b4f4ab28ac8e5e2c826442fac",
    ),
    (
        "metrics --tasks",
        "d48a42bc4a4e56986bdb1a04a08a0cd3b17998fe2eb14a477d036abdacfad6de",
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
        "f038d149f67270999767ed796e2f7d9ae64be177479c0c3f53279182a3ae8556",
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
        "ba3553440791983760a85dfdf681d128487a8ddd808d931b32fedc20ad91ba91",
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
        "410aebaf28f48dc85d472948eadf950d921e7a02d638abe118a965c125a511d4",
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
        "6376868da04832348394ed25fc6c4d81e3ab8967f7551bbf56a40818bc09e004",
    ),
    (
        "embed --limit 5",
        "641911953c7e8a64f454ec0321ee6835d31c2b5070292b24fe96c37be20290e4",
    ),
    (
        "validate",
        "cd4a4c41086d40f081ee19abd209502ca1d215778c24b280889689fc21bacec0",
    ),
    (
        "validate-paths",
        "ed111489871d7b72fce5dbc3a243a783664664d685c9e75ccc88d07be6f9c58b",
    ),
    (
        "verify compass/golden-capture",
        "44421094626bf2a851cfc9b8fbc7573aae913249abe60572df6415de153b21af",
    ),
    (
        "verify compass/golden-pass",
        "84f65b85278d01171ff7a4f3b663d8b9693eaf9d2880aeac2faa7b3ce3290e7e",
    ),
    (
        "verify no/such/concept",
        "adb113a0d7f277f13dfa49b2244365939f5bace537278bf5cffe54b5aae3d330",
    ),
    (
        "knowledge rebuild",
        "330a5541fa6cba34b3cc9ee17a6b4b816dfc1210f63c94ab041e355499c0d2db",
    ),
    (
        "knowledge embed",
        "896fce2ce3c6ce3955dd7e503394b357fad2a231701c40e071e51fbee1097a4c",
    ),
    (
        "skill generate src/cairn/graph",
        "b719275e4cb91263af0d0bfe69d4da74b5a5138619bed16752f3e88905aa2df0",
    ),
    (
        "skill generate rust/crates/cairn-build/src/config.rs",
        "cb481fee5d60e14049ba27efef529dd2b9ea783b8285e28f40db5e8368fa93b5",
    ),
    (
        "knowledge workflow sync",
        "24a3bc6c6e2fca755ad4de81bbd5dcba33a8bee621610c23d2a676ac2258e00d",
    ),
    (
        "knowledge workflow sync x --all",
        "51f77c5b8867fa96a56efdfe6b15d120dce340ac3cc41750fc7aacce9b88f2b9",
    ),
    (
        "knowledge workflow sync --dry-run --all",
        "b0b14036a73ba491ad9b0f78a06843265a1d80497b070ab71bf9ef4241d52f95",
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
        "71f52f1cf6618f86754c8141c915f5bcddd823a7135cf235bafa7faf387e0327",
    ),
    (
        "knowledge workflow sync golden sync workflow",
        "cacd05ba7ca70cf215a95e70a668ead844dc2c3cb1678d695d90882c54bdf162",
    ),
    (
        "knowledge workflow sync golden capture workflow",
        "333c1f88bf8a811720e771b714fff47182dbf7977f1d3945fead9c7a95c3c7c7",
    ),
    (
        "knowledge workflow sync no-such-workflow",
        "a33d81382c7c91967de0f7b8d8a7f58c53795c393848a2c8a4783a40d37d94f1",
    ),
    (
        "memory reflect",
        "bbb329ecbc356096ac20fdc774bc2677d7a40bb5d49ff3763c37caff07271a91",
    ),
    (
        "memory evolve memory/tribal/golden-evolve-me --body Revised body citing `resolve_store`.",
        "45cb2225c01dd1b2084acf1341d63ab87f4cd2a643750df9330078aed5484fb5",
    ),
    (
        "memory evolve no/such/memory",
        "10f46baa37fd8e735805b62c46fa66de72b09577a0b5a38565aff975baaf7849",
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
        "58c6887d53abe190b6ee86b31097a324914643cbf05835575e593646ee48c8e5",
    ),
    (
        "memory batch-critic",
        "6cd30882bebf964c208099b847ac602ebf9acf0b586bfc549606e4de9c87d29f",
    ),
    (
        "memory consolidate",
        "f48ae677c5c7e3412786e884a698502b4247823b654465a2bcc86824d08f369c",
    ),
    (
        "context src/cairn/paths.py",
        "8625b4eb97da4cb9754ea160fa7ad3900682e9eb85c40b636866a262819335b6",
    ),
    (
        "context rust/crates/cairn-build/src/builder.rs",
        "97dcdafbdb445fddad9efacfb1c064ed8a65eb76a9250a19147dd44713fb3c69",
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
        "7d51a2bd9092f51d4954031111e2d3a2fe219e27448a4ee67d917c67e4ab938c",
    ),
    (
        "status --knowledge <STORE_HOME>/empty-knowledge",
        "66730a82123237909bfc58de54797fa3a6fd13e5baff5b77e534d19e7a2e80f3",
    ),
    (
        "report --db <STORE_HOME>/missing.kg",
        "e7f16274a8484714c4eb170ed2028aae09e2187ffbcbf3c0420cd7d9195c4e27",
    ),
    (
        "uninstall --dry-run --graph-only",
        "90a66b5f2fafb37bbec57e777d7f3ea9fbe215f368bd0c2193567892e92f2b48",
    ),
    (
        "sync --workspace <WORKSPACE> --no-decay",
        "bd1dc85061111c14cf5fed3c2883bace75984c5adb1b026c549f605d4b392a50",
    ),
    (
        "knowledge import --staged --dir <STORE_HOME>/fed",
        "b1759f5c4d1f3ec9f03d92a54c8c6e6fd1f26b416efefeee0361297a60a971e7",
    ),
    (
        "knowledge import --staged --dir <STORE_HOME>/fed --ingest",
        "81b8a82423ccefc365ad0a8b7d75efc5c6d352303cb4ff09b25156163c947a22",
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
        "14d1bb890fcf939ff7d376dddf98251b9a511f98adf7de717e1ec3441617113b",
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
        "c144a3ae1902de410b0ef82672e250b53ee217d3b6ab72c6fe7d3019ddd2f337",
    ),
    (
        "rationale --help",
        "f676345a52074a55835ff92c803ea41cdbe4d6a47243050deaeed602b9daf095",
    ),
    (
        "viz --help",
        "c575841631482b8bb854a383a766529fe99c174d402f93ce81714e5b5dd69108",
    ),
    (
        "embed --help",
        "fb4e0aab4961f902e452ed784756a9a675f2097a7410903542e63da0ed32b9cd",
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
        "571de77848bf62e0162bb6a95edf112dd27952a35357c4f201c8c2d72eb06a7b",
    ),
    (
        "compass flow",
        "9d2a723c7a71ddd3c46b8ad2a5df1a12b519892d14dad2a7ea3ae5c714e9b807",
    ),
    (
        "wiki generate --help",
        "35d5d90be9c9aac91ca9b51f40a830093c2daef7b85138419e08e7a985850f78",
    ),
    (
        "wiki status --help",
        "7529485f718f9b09da91e140052cc10cfb6c6e4add883812143f00ba1bd1b8df",
    ),
    (
        "wiki retry --help",
        "de3ba239c1a58520004575bfeaa2e3910225ecfe46a445c491f26725fa95c1fc",
    ),
    (
        "wiki export",
        "423e5fe67cfe7bc9016b00744ba2a99411ec640a02d52bc7d40a1030ace8c0c6",
    ),
    (
        "wiki enrich",
        "b5e1d1fb40c2ba0719976277655fd9e5bace2035890f03236c715b01f6df680f",
    ),
    (
        "task",
        "d45ed03d8a652fe29f4cc3ad6b4c56b825bac8a5ae91b56a7e2f4a8bc94fd1d1",
    ),
    (
        "dataflow",
        "e9f3eb5f92a2394b84b764ed2d074928400ff4afb4992f02b1e9f49a2860df1b",
    ),
    (
        "pack",
        "0c71a481aa91334c7d4bb9088fef6290deb213938cc5921c2f1cf66f7b8c07c6",
    ),
    (
        "review --pre-submit --help",
        "2b82fad557198b937c9d4625dbb70a26497b125e0d62e1c3d055c5d062bc9c25",
    ),
    (
        "callers --fuzzy",
        "832f6b144ca251f18c69ea49d20cd8df7c16fedd5ef3dcb59fb343697c29e8fd",
    ),
    (
        "callees --fuzzy",
        "832f6b144ca251f18c69ea49d20cd8df7c16fedd5ef3dcb59fb343697c29e8fd",
    ),
    (
        "impact --fuzzy",
        "3fa3f2b48143363728fe26c03536a338825c10da0104c99ebcc84d94cea1c4f9",
    ),
    (
        "path --fuzzy",
        "3fa3f2b48143363728fe26c03536a338825c10da0104c99ebcc84d94cea1c4f9",
    ),
    (
        "blast --fuzzy",
        "e7fc5c086cf03f20293be7b386786cbda103aad42c5707c73d463af640423afe",
    ),
    (
        "impact --guard",
        "f795eb3db14cd59eeaa6d092f3c26d79d39777ae53efa354eea93315eb1e4615",
    ),
    (
        "impact --threshold",
        "0537741918a7b070d1081b18b534f10b47b6c0b9e40ee1cd255fbd8e818c1daf",
    ),
    (
        "skill generate --polish",
        "b468609b9de2ad4d2ddab4de1f2f270a71616e4c9d97469be828daadbe12d986",
    ),
    (
        "build",
        "e4f45442607efe5bd7f2b4b125e24d94d713b85493b9213e80a487533d9c5e89",
    ),
    (
        "stats",
        "9a4a489d2c8c6c73aaa6530f91d5b1cbcb2802e596192ff1997e5e1c930fe71f",
    ),
    (
        "blast",
        "e7fc5c086cf03f20293be7b386786cbda103aad42c5707c73d463af640423afe",
    ),
    (
        "wiki",
        "14aaaf9afcccd91eb673ff59654d55db2c6bc1b5b2419fe1ddae565ac0dee0bb",
    ),
    (
        "wiki import",
        "1690b5209ffff31a139c05ffc62d89696f2c8bb15ff5dae1f08e8c3cb5d32645",
    ),
    (
        "wiki show",
        "824002361759a8c00fe0a0756ce387678830df5302d9cd61c6ff65259c95b5e6",
    ),
    (
        "wiki remove",
        "2c254d1d3fefc84bfef00939c0293d47750c6b62ae4ee935816fee0b8220c321",
    ),
    (
        "knowledge ingest",
        "034c4c09b31567d7206dcfca1574444fd6216270e3b4c5008ad52d475589712d",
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
            let decimal_fraction = text[..statement.start()].ends_with('.');
            if decimal_fraction
                || text[statement.end()..].starts_with('/')
                || &count[1] == MCP_TOOL_COUNT
            {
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
