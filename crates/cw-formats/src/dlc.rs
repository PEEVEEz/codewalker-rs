//! DLC pack descriptors (port of `DlcSetupFile.cs` and `DlcContentFile.cs`).
//!
//! * `setup2.xml` -> [`DlcSetupFile`]
//! * `content.xml` -> [`DlcContentFile`]
//! * `extramount.xml` / `extratitleupdates.xml` -> [`DlcExtraFolderMountFile`] / [`DlcExtraTitleUpdateFile`]
//!
//! The C# `LoadDicts` / `RpfFile` glue (which needs the RPF manager) is left to
//! the caller; this module only parses the XML.

use cw_core::{Error, Result};
use roxmltree::{Document, Node};

fn parse(xml: &str) -> Result<Document<'_>> {
    Document::parse(xml.trim_start_matches('\u{feff}'))
        .map_err(|e| Error::invalid(format!("xml: {e}")))
}

/// Concatenated text of a node and its descendants (C# `InnerText`).
fn inner_text(n: Node<'_, '_>) -> String {
    n.descendants()
        .filter(|d| d.is_text())
        .filter_map(|d| d.text())
        .collect()
}

/// Inner text of the first child element named `name` (empty if absent).
fn child_text(n: Node<'_, '_>, name: &str) -> String {
    n.children()
        .find(|c| c.is_element() && c.has_tag_name(name))
        .map(inner_text)
        .unwrap_or_default()
}

fn child_el<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children()
        .find(|c| c.is_element() && c.has_tag_name(name))
}

/// `value="..."` attribute as bool (C# `bool.TryParse`, false on failure).
fn bool_attr(n: Option<Node<'_, '_>>, attr: &str) -> bool {
    n.and_then(|n| n.attribute(attr))
        .map(|v| v.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn int_attr(n: Option<Node<'_, '_>>, attr: &str) -> i32 {
    n.and_then(|n| n.attribute(attr))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0)
}

/// Group of content change sets in `setup2.xml` (C# `DlcSetupContentChangesetGroup`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DlcSetupContentChangesetGroup {
    /// `NameHash`.
    pub name_hash: String,
    /// `ContentChangeSets/Item` texts.
    pub content_change_sets: Vec<String>,
}

/// Parsed `setup2.xml` (C# `DlcSetupFile`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DlcSetupFile {
    pub device_name: String,
    pub dat_file: String,
    pub name_hash: String,
    pub content_change_set_groups: Vec<DlcSetupContentChangesetGroup>,
    pub ty: String,
    pub time_stamp: String,
    pub order: i32,
    pub minor_order: i32,
    pub sub_pack_count: i32,
    pub is_level_pack: bool,
}

impl DlcSetupFile {
    /// Parse the XML text of a `setup2.xml`.
    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = parse(xml)?;
        let root = doc.root_element();
        let mut f = DlcSetupFile {
            device_name: child_text(root, "deviceName"),
            dat_file: child_text(root, "datFile"),
            name_hash: child_text(root, "nameHash"),
            ty: child_text(root, "type"),
            time_stamp: child_text(root, "timeStamp"),
            order: int_attr(child_el(root, "order"), "value"),
            minor_order: int_attr(child_el(root, "minorOrder"), "value"),
            sub_pack_count: int_attr(child_el(root, "subPackCount"), "value"),
            is_level_pack: bool_attr(child_el(root, "isLevelPack"), "value"),
            ..Default::default()
        };
        if let Some(groups) = child_el(root, "contentChangeSetGroups") {
            for item in groups
                .children()
                .filter(|c| c.is_element() && c.has_tag_name("Item"))
            {
                let mut g = DlcSetupContentChangesetGroup {
                    name_hash: child_text(item, "NameHash"),
                    ..Default::default()
                };
                if let Some(sets) = child_el(item, "ContentChangeSets") {
                    g.content_change_sets = sets
                        .children()
                        .filter(|c| c.is_element() && c.has_tag_name("Item"))
                        .map(inner_text)
                        .collect();
                }
                f.content_change_set_groups.push(g);
            }
        }
        Ok(f)
    }

    /// Parse from raw bytes (UTF-8, BOM tolerated).
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Self::from_xml(&String::from_utf8_lossy(data))
    }
}

impl std::fmt::Display for DlcSetupFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}, {}, {}, {}, {}, {} groups, {}",
            self.device_name,
            self.dat_file,
            self.name_hash,
            self.ty,
            self.order,
            self.content_change_set_groups.len(),
            self.time_stamp
        )
    }
}

/// One `dataFiles/Item` of `content.xml` (C# `DlcContentDataFile`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DlcContentDataFile {
    pub filename: String,
    pub file_type: String,
    pub contents: String,
    pub install_partition: String,
    pub overlay: bool,
    pub disabled: bool,
    pub persistent: bool,
    pub load_completely: bool,
    pub locked: bool,
}

impl DlcContentDataFile {
    fn from_node(node: Node<'_, '_>) -> Self {
        let mut d = Self::default();
        for c in node.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "filename" => d.filename = inner_text(c),
                "fileType" => d.file_type = inner_text(c),
                "contents" => d.contents = inner_text(c),
                "installPartition" => d.install_partition = inner_text(c),
                "overlay" => d.overlay = bool_attr(Some(c), "value"),
                "disabled" => d.disabled = bool_attr(Some(c), "value"),
                "persistent" => d.persistent = bool_attr(Some(c), "value"),
                "loadCompletely" => d.load_completely = bool_attr(Some(c), "value"),
                "locked" => d.locked = bool_attr(Some(c), "value"),
                _ => {}
            }
        }
        d
    }
}

/// `executionConditions` of a change set (C# `DlcContentChangeSetExecutionConditions`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DlcContentChangeSetExecutionConditions {
    pub active_changeset_conditions: String,
    pub generic_conditions: String,
}

/// A content change set (C# `DlcContentChangeSet`). List fields are `None` when
/// the element is absent or has no children, as in C#.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DlcContentChangeSet {
    pub change_set_name: Option<String>,
    pub files_to_invalidate: Option<Vec<String>>,
    pub files_to_disable: Option<Vec<String>>,
    pub files_to_enable: Option<Vec<String>>,
    pub txd_to_load: Option<Vec<String>>,
    pub txd_to_unload: Option<Vec<String>>,
    pub resident_resources: Option<Vec<String>>,
    pub unregister_resources: Option<Vec<String>>,
    pub map_change_set_data: Option<Vec<DlcContentChangeSet>>,
    pub associated_map: Option<String>,
    pub requires_loading_screen: bool,
    pub loading_screen_context: Option<String>,
    pub use_cache_loader: bool,
    pub execution_conditions: Option<DlcContentChangeSetExecutionConditions>,
}

fn string_array(n: Node<'_, '_>) -> Option<Vec<String>> {
    let has_children = n
        .children()
        .any(|c| c.is_element() || c.text().is_some_and(|t| !t.trim().is_empty()));
    if !has_children {
        return None;
    }
    Some(
        n.children()
            .filter(|c| c.is_element())
            .map(inner_text)
            .collect(),
    )
}

impl DlcContentChangeSet {
    fn from_node(node: Node<'_, '_>) -> Self {
        let mut s = Self::default();
        for c in node.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "changeSetName" => s.change_set_name = Some(inner_text(c)),
                "filesToInvalidate" => s.files_to_invalidate = string_array(c),
                "filesToDisable" => s.files_to_disable = string_array(c),
                "filesToEnable" => s.files_to_enable = string_array(c),
                "txdToLoad" => s.txd_to_load = string_array(c),
                "txdToUnload" => s.txd_to_unload = string_array(c),
                "residentResources" => s.resident_resources = string_array(c),
                "unregisterResources" => s.unregister_resources = string_array(c),
                "mapChangeSetData" => {
                    s.map_change_set_data = Some(
                        c.children()
                            .filter(|x| x.is_element())
                            .map(Self::from_node)
                            .collect(),
                    )
                }
                "associatedMap" => s.associated_map = Some(inner_text(c)),
                "requiresLoadingScreen" => s.requires_loading_screen = bool_attr(Some(c), "value"),
                "loadingScreenContext" => s.loading_screen_context = Some(inner_text(c)),
                "useCacheLoader" => s.use_cache_loader = bool_attr(Some(c), "value"),
                "executionConditions" => {
                    let mut e = DlcContentChangeSetExecutionConditions::default();
                    for x in c.children().filter(|x| x.is_element()) {
                        match x.tag_name().name() {
                            "activeChangesetConditions" => {
                                e.active_changeset_conditions = inner_text(x)
                            }
                            "genericConditions" => e.generic_conditions = inner_text(x),
                            _ => {}
                        }
                    }
                    s.execution_conditions = Some(e);
                }
                _ => {}
            }
        }
        s
    }

    /// Display name: change set name, else associated map.
    pub fn name(&self) -> Option<&str> {
        self.change_set_name
            .as_deref()
            .or(self.associated_map.as_deref())
    }
}

/// Parsed `content.xml` (C# `DlcContentFile`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DlcContentFile {
    pub data_files: Vec<DlcContentDataFile>,
    pub content_change_sets: Vec<DlcContentChangeSet>,
}

impl DlcContentFile {
    /// Parse the XML text of a `content.xml`.
    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = parse(xml)?;
        let mut f = DlcContentFile::default();
        for node in doc.root_element().children().filter(|c| c.is_element()) {
            match node.tag_name().name() {
                "dataFiles" => {
                    f.data_files = node
                        .children()
                        .filter(|c| c.is_element())
                        .map(DlcContentDataFile::from_node)
                        .collect()
                }
                "contentChangeSets" => {
                    f.content_change_sets = node
                        .children()
                        .filter(|c| c.is_element())
                        .map(DlcContentChangeSet::from_node)
                        .collect()
                }
                // disabledFiles, includedXmlFiles, includedDataFiles, patchFiles: ignored as in C#.
                _ => {}
            }
        }
        Ok(f)
    }

    /// Parse from raw bytes (UTF-8, BOM tolerated).
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Self::from_xml(&String::from_utf8_lossy(data))
    }

    /// Find a data file by exact file name.
    pub fn data_file(&self, filename: &str) -> Option<&DlcContentDataFile> {
        self.data_files.iter().find(|d| d.filename == filename)
    }
}

/// One `FolderMounts/Item` (C# `DlcExtraFolderMount`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DlcExtraFolderMount {
    pub ty: Option<String>,
    pub platform: Option<String>,
    pub path: String,
    pub mount_as: String,
}

/// Parsed extra folder mount file (C# `DlcExtraFolderMountFile`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DlcExtraFolderMountFile {
    pub folder_mounts: Vec<DlcExtraFolderMount>,
}

/// Items of `<root_name>/<list_name>/Item`.
fn items<'a, 'i>(doc: &'a Document<'i>, root_name: &str, list_name: &str) -> Vec<Node<'a, 'i>> {
    let root = doc.root_element();
    if !root.has_tag_name(root_name) {
        return Vec::new();
    }
    child_el(root, list_name)
        .map(|l| {
            l.children()
                .filter(|c| c.is_element() && c.has_tag_name("Item"))
                .collect()
        })
        .unwrap_or_default()
}

impl DlcExtraFolderMountFile {
    /// Parse the XML text (`SExtraFolderMountData/FolderMounts/Item`).
    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = parse(xml)?;
        let folder_mounts = items(&doc, "SExtraFolderMountData", "FolderMounts")
            .into_iter()
            .map(|n| DlcExtraFolderMount {
                ty: n.attribute("type").map(str::to_string),
                platform: n.attribute("platform").map(str::to_string),
                path: child_text(n, "path"),
                mount_as: child_text(n, "mountAs"),
            })
            .collect();
        Ok(Self { folder_mounts })
    }
}

/// One `Mounts/Item` (C# `DlcExtraTitleUpdateMount`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DlcExtraTitleUpdateMount {
    pub ty: Option<String>,
    pub device_name: String,
    pub path: String,
}

/// Parsed extra title update file (C# `DlcExtraTitleUpdateFile`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DlcExtraTitleUpdateFile {
    pub mounts: Vec<DlcExtraTitleUpdateMount>,
}

impl DlcExtraTitleUpdateFile {
    /// Parse the XML text (`SExtraTitleUpdateData/Mounts/Item`).
    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = parse(xml)?;
        let mounts = items(&doc, "SExtraTitleUpdateData", "Mounts")
            .into_iter()
            .map(|n| DlcExtraTitleUpdateMount {
                ty: n.attribute("type").map(str::to_string),
                device_name: child_text(n, "deviceName"),
                path: child_text(n, "path"),
            })
            .collect();
        Ok(Self { mounts })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETUP: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<SSetupData>
  <deviceName>dlc_mpheist</deviceName>
  <datFile>content.xml</datFile>
  <nameHash>mpheist</nameHash>
  <contentChangeSetGroups>
    <Item>
      <NameHash>GROUP_STARTUP</NameHash>
      <ContentChangeSets>
        <Item>mpheist_AUTOREGISTER</Item>
        <Item>mpheist_MAP</Item>
      </ContentChangeSets>
    </Item>
  </contentChangeSetGroups>
  <type>EXTRACONTENT_COMPAT_PACK</type>
  <timeStamp>06/24/2014 14:26:38</timeStamp>
  <order value="8" />
  <minorOrder value="1" />
  <subPackCount value="2" />
  <isLevelPack value="true" />
</SSetupData>"#;

    const CONTENT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<CDataFileMgr__ContentsOfDataFileXml>
  <disabledFiles />
  <includedXmlFiles />
  <dataFiles>
    <Item>
      <filename>dlc_mpheist:/%PLATFORM%/levels/gta5/vehicles.rpf</filename>
      <fileType>RPF_FILE</fileType>
      <overlay value="false" />
      <disabled value="true" />
      <persistent value="True" />
      <locked value="false" />
      <contents>VEHICLES</contents>
      <installPartition>x</installPartition>
    </Item>
    <Item>
      <filename>dlc_mpheist:/x64/extra.rpf</filename>
      <fileType>EXTRA_FOLDER_MOUNT_DATA</fileType>
    </Item>
  </dataFiles>
  <contentChangeSets>
    <Item>
      <changeSetName>MPHEIST_AUTOREGISTER</changeSetName>
      <filesToInvalidate />
      <filesToEnable>
        <Item>dlc_mpheist:/a.rpf</Item>
        <Item>dlc_mpheist:/b.rpf</Item>
      </filesToEnable>
      <mapChangeSetData>
        <Item>
          <associatedMap>mp_heist_map</associatedMap>
          <requiresLoadingScreen value="true" />
        </Item>
      </mapChangeSetData>
      <executionConditions>
        <activeChangesetConditions>COND</activeChangesetConditions>
      </executionConditions>
    </Item>
  </contentChangeSets>
</CDataFileMgr__ContentsOfDataFileXml>"#;

    #[test]
    fn setup() {
        let f = DlcSetupFile::from_xml(SETUP).unwrap();
        assert_eq!(f.device_name, "dlc_mpheist");
        assert_eq!(f.dat_file, "content.xml");
        assert_eq!(f.name_hash, "mpheist");
        assert_eq!(f.ty, "EXTRACONTENT_COMPAT_PACK");
        assert_eq!(f.time_stamp, "06/24/2014 14:26:38");
        assert_eq!((f.order, f.minor_order, f.sub_pack_count), (8, 1, 2));
        assert!(f.is_level_pack);
        assert_eq!(f.content_change_set_groups.len(), 1);
        assert_eq!(f.content_change_set_groups[0].name_hash, "GROUP_STARTUP");
        assert_eq!(
            f.content_change_set_groups[0].content_change_sets,
            vec!["mpheist_AUTOREGISTER", "mpheist_MAP"]
        );
        assert!(f.to_string().contains("1 groups"));
    }

    #[test]
    fn content() {
        let f = DlcContentFile::from_xml(CONTENT).unwrap();
        assert_eq!(f.data_files.len(), 2);
        let d = &f.data_files[0];
        assert_eq!(d.file_type, "RPF_FILE");
        assert!(d.disabled && d.persistent && !d.overlay && !d.locked);
        assert_eq!(d.contents, "VEHICLES");
        assert_eq!(f.data_files[1].file_type, "EXTRA_FOLDER_MOUNT_DATA");
        assert!(f.data_file("dlc_mpheist:/x64/extra.rpf").is_some());

        let cs = &f.content_change_sets[0];
        assert_eq!(cs.name(), Some("MPHEIST_AUTOREGISTER"));
        assert_eq!(cs.files_to_invalidate, None);
        assert_eq!(
            cs.files_to_enable.as_deref().unwrap(),
            ["dlc_mpheist:/a.rpf", "dlc_mpheist:/b.rpf"]
        );
        let maps = cs.map_change_set_data.as_ref().unwrap();
        assert_eq!(maps[0].associated_map.as_deref(), Some("mp_heist_map"));
        assert!(maps[0].requires_loading_screen);
        assert_eq!(
            cs.execution_conditions
                .as_ref()
                .unwrap()
                .active_changeset_conditions,
            "COND"
        );
    }

    #[test]
    fn extra_files_and_errors() {
        let m = DlcExtraFolderMountFile::from_xml(
            r#"<SExtraFolderMountData><FolderMounts><Item type="x" platform="p"><path>a</path><mountAs>b</mountAs></Item></FolderMounts></SExtraFolderMountData>"#,
        )
        .unwrap();
        assert_eq!(m.folder_mounts[0].mount_as, "b");
        assert_eq!(m.folder_mounts[0].platform.as_deref(), Some("p"));
        let t = DlcExtraTitleUpdateFile::from_xml(
            r#"<SExtraTitleUpdateData><Mounts><Item type="t"><deviceName>d</deviceName><path>p</path></Item></Mounts></SExtraTitleUpdateData>"#,
        )
        .unwrap();
        assert_eq!(t.mounts[0].device_name, "d");
        assert!(DlcSetupFile::from_xml("<a><b></a>").is_err());
        assert!(
            DlcContentFile::from_bytes(b"\xEF\xBB\xBF<r><dataFiles/></r>")
                .unwrap()
                .data_files
                .is_empty()
        );
    }
}
