//! `unity_my_assets_cloud`, the account-level counterpart of `unity_my_assets`: what the user
//! owns, store-wide search, and the download of an owned package.

use std::rc::Rc;

use async_trait::async_trait;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::dir::Kind;
use sb_js::json::{self, Object, Value};
use sb_js::jsre::RegExp;
use sb_js::{JsString, path};
use sb_rt::start;

use super::asset_store_cloud::{
    PurchasedPackage, UnityAssetStoreClient, create_unity_asset_store_client,
};
use super::tool_input::{failed, joined, js, nullish, number_of, said, text_or, thrown};
use crate::assets_local::machine;
use crate::fsx;

pub use super::asset_store_cloud::is_unity_linked;

const ACTIONS: [&str; 4] = ["search", "purchases", "download", "download-info"];

/// `clientFactory`: what stands in for [`create_unity_asset_store_client`].
pub type ClientFactory = Rc<dyn Fn() -> Result<Rc<UnityAssetStoreClient>, AppError>>;

/// The local Asset Store download cache roots, the ones `unity_my_assets` reads.
fn cache_roots() -> Vec<String> {
    vec![path::join(&[
        &machine::homedir(),
        "Library",
        "Unity",
        "Asset Store-5.x",
    ])]
}

fn walk(dir: &str, depth: u32, names: &mut Vec<JsString>) -> std::io::Result<()> {
    if depth > 3 {
        return Ok(());
    }
    for entry in fsx::read_dir(dir)? {
        let name = entry.name;
        if entry.kind == Kind::Directory {
            walk(&path::join(&[dir, &name]), depth + 1, names)?;
        } else if sb_js::to_lower_case(&name).ends_with(".unitypackage") {
            // The extension is ASCII, so what the regex cuts is the last twelve units.
            let units: Vec<u16> = name.encode_utf16().collect();
            let cut = match RegExp::from_str(r"\.unitypackage$", "i")
                .ok()
                .and_then(|mut re| re.try_exec(&units).ok().flatten())
                .and_then(|found| found.get(0))
            {
                Some((at, _)) => &units[..at],
                None => &units[..],
            };
            names.push(JsString::from_units(cut.to_vec()));
        }
    }
    Ok(())
}

fn list_cached_package_names() -> Vec<JsString> {
    let mut names = Vec::new();
    for root in cache_roots() {
        if !fsx::exists(&root) {
            continue;
        }
        // An unreadable cache directory must not break the cloud query.
        let _ = walk(&root, 0, &mut names);
    }
    names
}

/// Loose title match: `t.toLowerCase().replace(/[^a-z0-9]/g, "")`.
fn normalize_title(title: &JsString) -> Vec<u8> {
    sb_js::to_lower_case(&title.to_string_lossy())
        .bytes()
        .filter(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        .collect()
}

fn contains(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|w| w == part)
}

#[must_use]
pub fn mark_downloaded(
    purchases: &[PurchasedPackage],
    cached_names: &[JsString],
) -> Vec<PurchasedPackage> {
    let cache: Vec<Vec<u8>> = cached_names.iter().map(normalize_title).collect();
    purchases
        .iter()
        .map(|purchase| {
            let title = normalize_title(&purchase.title);
            // Equality, or a containment whose shorter side is a distinctive name.
            let downloaded_locally = cache.iter().any(|cached| {
                if title.is_empty() || cached.is_empty() {
                    return false;
                }
                if *cached == title {
                    return true;
                }
                cached.len().min(title.len()) >= 6
                    && (contains(cached, &title) || contains(&title, cached))
            });
            PurchasedPackage {
                downloaded_locally,
                ..purchase.clone()
            }
        })
        .collect()
}

/// `unity_my_assets_cloud`.
#[derive(Clone, Default)]
pub struct MyAssetsCloudTool {
    client_factory: Option<ClientFactory>,
    /// Stands in for the scan of the download cache.
    cached_names: Option<Rc<dyn Fn() -> Vec<JsString>>>,
    /// Where `download` writes; Unity's own cache root by default.
    cache_root: Option<Rc<dyn Fn() -> String>>,
}

impl MyAssetsCloudTool {
    #[must_use]
    pub fn new(
        client_factory: Option<ClientFactory>,
        cached_names: Option<Rc<dyn Fn() -> Vec<JsString>>>,
        cache_root: Option<Rc<dyn Fn() -> String>>,
    ) -> Self {
        Self {
            client_factory,
            cached_names,
            cache_root,
        }
    }

    async fn act(
        &self,
        action: &str,
        client: &Rc<UnityAssetStoreClient>,
        input: &Object,
        limit: f64,
        offset: f64,
    ) -> Result<ToolExecutionResult, AppError> {
        let trimmed = |key: &str| -> Result<JsString, AppError> {
            let text = text_or(input, key, "")?;
            Ok(JsString::from_units(
                sb_js::trim_units(text.units()).to_vec(),
            ))
        };
        let client = Rc::clone(client);
        match action {
            "search" => {
                let query = trimmed("query")?;
                if query.units().is_empty() {
                    return Ok(failed("Error: search needs a query"));
                }
                let asked = query.clone();
                let hits = start(async move { client.search_store(&asked, limit).await }).await?;
                if hits.is_empty() {
                    return Ok(said(joined(&[
                        &js("No store results for \""),
                        &query,
                        &js("\"."),
                    ])));
                }
                let lines: Vec<JsString> = hits
                    .iter()
                    .map(|hit| {
                        let publisher = publisher_of(hit.publisher.as_ref());
                        joined(&[
                            &js("• "),
                            &hit.title,
                            &js(" (id "),
                            &hit.id,
                            &publisher,
                            &js(")"),
                        ])
                    })
                    .collect();
                Ok(said(lines_of(&lines)))
            }
            "purchases" => {
                let purchases =
                    start(async move { client.list_purchases(limit, offset).await }).await?;
                if purchases.is_empty() {
                    return Ok(said(if offset == 0.0 {
                        "The account owns no packages (or the library is private and unread)."
                    } else {
                        "No more purchases past this offset."
                    }));
                }
                let cached = self
                    .cached_names
                    .as_ref()
                    .map_or_else(list_cached_package_names, |names| names());
                let lines: Vec<JsString> = mark_downloaded(&purchases, &cached)
                    .iter()
                    .map(|p| {
                        let publisher = publisher_of(p.publisher.as_ref());
                        joined(&[
                            &js("• "),
                            &p.title,
                            &js(" (productId "),
                            &p.product_id,
                            &publisher,
                            &js(")"),
                            &js(if p.downloaded_locally {
                                " — ON DISK"
                            } else {
                                " — not downloaded"
                            }),
                        ])
                    })
                    .collect();
                Ok(said(lines_of(&lines)))
            }
            "download" => {
                let product_id = trimmed("productId")?;
                if product_id.units().is_empty() {
                    return Ok(failed("Error: download needs productId"));
                }
                let root = self.cache_root.as_ref().map_or_else(
                    || cache_roots().into_iter().next().unwrap_or_default(),
                    |root| root(),
                );
                let id = product_id.clone();
                let downloaded =
                    start(async move { client.download_package(&id, &root).await }).await?;
                let name = downloaded.filename.units();
                let name = match RegExp::from_str(r"\.unitypackage$", "i")
                    .map_err(thrown)?
                    .try_exec(name)
                    .map_err(thrown)?
                    .and_then(|found| found.get(0))
                {
                    Some((at, _)) => JsString::from_units(name[..at].to_vec()),
                    None => downloaded.filename.clone(),
                };
                Ok(said(joined(&[
                    &js("Downloaded "),
                    &product_id,
                    &js(&format!(
                        " ({} bytes) to {}\nNext: unity_import_asset_package with packagePath \"{}\" — or by name \"",
                        downloaded.bytes, downloaded.package_path, downloaded.package_path
                    )),
                    &name,
                    &js("\", it is now in the local cache."),
                ])))
            }
            _ => {
                let product_id = trimmed("productId")?;
                if product_id.units().is_empty() {
                    return Ok(failed("Error: download-info needs productId"));
                }
                let id = product_id.clone();
                let info = start(async move { client.get_download_info(&id).await }).await?;
                Ok(said(joined(&[
                    &js("Signed download for "),
                    &product_id,
                    &js(": "),
                    &info.url,
                    &js(
                        "\nDownload it to disk (curl -L), then unity_import_asset_package with packagePath.",
                    ),
                ])))
            }
        }
    }
}

/// `publisher ? `, ${publisher}` : ""`.
fn publisher_of(publisher: Option<&JsString>) -> JsString {
    publisher
        .filter(|p| !p.units().is_empty())
        .map_or_else(JsString::new, |p| joined(&[&js(", "), p]))
}

fn lines_of(lines: &[JsString]) -> JsString {
    let parts: Vec<&[u16]> = lines.iter().map(JsString::units).collect();
    JsString::from_units(parts.join(&u16::from(b'\n')))
}

/// `Number(input[key] ?? fallback) || otherwise`.
fn count(input: &Object, key: &str, fallback: f64, otherwise: f64) -> Result<f64, AppError> {
    let n = nullish(input, key).map_or(Ok(fallback), |v| number_of(Some(v)))?;
    Ok(if n == 0.0 || n.is_nan() { otherwise } else { n })
}

#[async_trait(?Send)]
impl IToolBase for MyAssetsCloudTool {
    fn name(&self) -> String {
        "unity_my_assets_cloud".to_owned()
    }

    fn description(&self) -> String {
        include_str!("texts/my_assets_cloud.description.txt").to_owned()
    }

    fn input_schema(&self) -> Object {
        match json::parse(include_str!("texts/my_assets_cloud.schema.json")) {
            Ok(Value::Object(ref schema)) => schema.clone(),
            _ => Object::new(),
        }
    }

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let action = text_or(&input, "action", "")?.to_string_lossy();
        if !ACTIONS.contains(&action.as_str()) {
            return Ok(failed(
                format!("Error: action must be one of {}", ACTIONS.join(", ")).as_str(),
            ));
        }

        let client = match &self.client_factory {
            Some(factory) => factory(),
            None => create_unity_asset_store_client(None),
        };
        let client = match client {
            Ok(client) => client,
            Err(error) if error.name == "UnityLinkMissingError" => {
                return Ok(failed(format!("Error: {}", error.message).as_str()));
            }
            Err(error) => return Err(error),
        };

        let limit = 200.0_f64.min(1.0_f64.max(count(&input, "limit", 20.0, 20.0)?));
        let offset = 0.0_f64.max(count(&input, "offset", 0.0, 0.0)?);

        Ok(self
            .act(&action, &client, &input, limit, offset)
            .await
            .unwrap_or_else(|error| failed(format!("Error: {}", error.message).as_str())))
    }
}

impl ITool for MyAssetsCloudTool {}
