use anyhow::{ensure, Result};
use eframe::egui;
use std::io::{Seek, Write};

pub(crate) struct ExportTask {
    owner: crate::ui_dialogs::OwnerIdentity,
    picker: Option<crate::file_picker_broker::Ticket>,
    rows: Option<Box<dyn FnOnce() -> Vec<Vec<String>> + Send>>,
    xlsx: bool,
    receiver: Option<std::sync::mpsc::Receiver<Result<bool>>>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl ExportTask {
    pub fn start(
        ctx: &egui::Context,
        broker: &mut crate::file_picker_broker::Broker,
        viewport: egui::ViewportId,
        make_rows: impl FnOnce() -> Vec<Vec<String>> + Send + 'static,
        xlsx: bool,
        name: &str,
    ) -> Result<Self> {
        let owner = crate::ui_dialogs::owner_identity(ctx, viewport).ok_or_else(|| {
            anyhow::anyhow!(crate::network_diagnostics::NetworkError(
                "msg.cc993a7d4be5ccd4"
            ))
        })?;
        broker.activate_owner(owner);
        let extension = if xlsx { "xlsx" } else { "csv" };
        let request = crate::file_picker::Request {
            id: egui::Id::unique(("network-export", name)),
            owner: viewport,
            title: None,
            mode: crate::file_picker::Mode::SaveFile,
            directory: directories::BaseDirs::new()
                .map(|dirs| dirs.home_dir().to_path_buf())
                .unwrap_or_default(),
            suggested_name: format!("{name}.{extension}").into(),
            filters: vec![crate::file_picker::Filter {
                label: if xlsx {
                    "XLSX"
                } else {
                    "msg.ad618e866cee3838"
                },
                extensions: vec![extension.into()],
            }],
        };
        let picker = broker.client().submit(request, owner).map_err(|_| {
            anyhow::anyhow!(crate::network_diagnostics::NetworkError(
                "msg.cc993a7d4be5ccd4"
            ))
        })?;
        Ok(Self {
            owner,
            picker: Some(picker),
            rows: Some(Box::new(make_rows)),
            xlsx,
            receiver: None,
            cancelled: Default::default(),
        })
    }
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<Result<bool>> {
        use std::sync::atomic::Ordering;
        if !crate::ui_dialogs::owner_identity_live(ctx, self.owner) {
            self.cancelled.store(true, Ordering::Release);
            return Some(Ok(false));
        }
        if let Some(picker) = &self.picker {
            if let Some(reply) = picker.try_take() {
                self.picker = None;
                match reply {
                    crate::file_picker_broker::Reply::Cancelled => return Some(Ok(false)),
                    crate::file_picker_broker::Reply::Failed(error) => {
                        return Some(Err(error.into()))
                    }
                    crate::file_picker_broker::Reply::Selected(selection) => {
                        let Some(path) = selection.paths.into_iter().next() else {
                            return Some(Ok(false));
                        };
                        let confirmed = selection.overwrite_confirmed;
                        let rows = self.rows.take().expect("export rows available");
                        let xlsx = self.xlsx;
                        let cancel = self.cancelled.clone();
                        let repaint = ctx.clone();
                        let (send, receive) = std::sync::mpsc::channel();
                        let started = std::thread::Builder::new()
                            .name("network-export".into())
                            .spawn(move || {
                                let result = (|| {
                                    if cancel.load(Ordering::Acquire) {
                                        return Ok(false);
                                    }
                                    let rows = rows();
                                    let parent = parent_dir(&path);
                                    let temp = tempfile::tempdir_in(parent)?;
                                    let staged = temp.path().join("export");
                                    if xlsx {
                                        write(&staged, &rows)?;
                                    } else {
                                        write_tsv(&staged, &rows)?;
                                    }
                                    if cancel.load(Ordering::Acquire) {
                                        return Ok(false);
                                    }
                                    let mut file = tempfile::NamedTempFile::new_in(parent)?;
                                    std::io::copy(&mut std::fs::File::open(staged)?, &mut file)?;
                                    if cancel.load(Ordering::Acquire) {
                                        return Ok(false);
                                    }
                                    if confirmed {
                                        crate::export_file::publish(file, &path)?;
                                    } else {
                                        file.as_file().sync_all()?;
                                        file.persist_noclobber(&path).map_err(|e| e.error)?;
                                        crate::export_file::success();
                                    }
                                    Ok(true)
                                })();
                                let _ = send.send(result);
                                repaint.request_repaint();
                            });
                        if let Err(error) = started {
                            return Some(Err(error.into()));
                        }
                        self.receiver = Some(receive);
                    }
                }
            }
        }
        if let Some(receiver) = &self.receiver {
            match receiver.try_recv() {
                Ok(result) => return Some(result),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    return Some(Err(anyhow::anyhow!(
                        crate::network_diagnostics::NetworkError("msg.338fa715e4c37d54")
                    )))
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        None
    }
}
impl Drop for ExportTask {
    fn drop(&mut self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

fn parent_dir(path: &std::path::Path) -> &std::path::Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."))
}

fn write_tsv(path: &std::path::Path, rows: &[Vec<String>]) -> Result<()> {
    let directory = parent_dir(path);
    let mut output = tempfile::NamedTempFile::new_in(directory)?;
    output.write_all(&[0xef, 0xbb, 0xbf])?;
    for row in rows {
        for (i, value) in row.iter().enumerate() {
            if i > 0 {
                output.write_all(b"\t")?;
            }
            let value = if value.starts_with(['=', '+', '-', '@', '\t', '\r', '\n'])
                || value.trim_start().starts_with(['=', '+', '-', '@'])
            {
                format!("'{value}")
            } else {
                value.clone()
            };
            write!(output, "\"{}\"", value.replace('"', "\"\""))?;
        }
        output.write_all(b"\r\n")?;
    }
    output.flush()?;
    output.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

fn column_name(mut count: usize) -> String {
    let mut result = String::new();
    while count > 0 {
        count -= 1;
        result.insert(0, (b'A' + (count % 26) as u8) as char);
        count /= 26;
    }
    result
}

fn xml(value: &str) -> String {
    value
        .chars()
        .filter(|c| {
            (*c >= ' ' || matches!(c, '\n' | '\r' | '\t')) && !matches!(*c, '\u{FFFE}' | '\u{FFFF}')
        })
        .take(32767)
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}
pub(crate) fn write(path: &std::path::Path, rows: &[Vec<String>]) -> Result<()> {
    ensure!(
        rows.len() <= 1_048_576 && rows.iter().all(|r| r.len() <= 16384),
        crate::network_diagnostics::NetworkError("msg.4fdcea46cdc5f884")
    );
    let mut sheet = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?><worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetViews><sheetView workbookViewId=\"0\"><pane ySplit=\"1\" topLeftCell=\"A2\" state=\"frozen\"/></sheetView></sheetViews><sheetData>");
    for (index, row) in rows.iter().enumerate() {
        sheet.push_str(&format!("<row r=\"{}\">", index + 1));
        for value in row {
            sheet.push_str(&format!(
                "<c t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                xml(value)
            ));
        }
        sheet.push_str("</row>");
    }
    sheet.push_str(&format!(
        "</sheetData><autoFilter ref=\"A1:{}{}\"/></worksheet>",
        column_name(rows.iter().map(Vec::len).max().unwrap_or(1).max(1)),
        rows.len().max(1)
    ));
    let sheet_name = xml(crate::i18n::text("msg.1744b96470b51bf3")).replace('"', "&quot;");
    let workbook = format!("<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"{sheet_name}\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>");
    let entries = [
        ("[Content_Types].xml", "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/></Types>"),
        ("_rels/.rels", "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"),
        ("xl/workbook.xml", workbook.as_str()),
        ("xl/_rels/workbook.xml.rels", "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>"),
        ("xl/worksheets/sheet1.xml", sheet.as_str()),
    ];
    let directory = parent_dir(path);
    let mut output = tempfile::NamedTempFile::new_in(directory)?;
    let mut central = Vec::new();
    let zip_limit_err = || anyhow::anyhow!(crate::network_diagnostics::NetworkError("msg.4fdcea46cdc5f884"));
    for (name, contents) in entries {
        let name = name.as_bytes();
        let data = contents.as_bytes();
        let offset = u32::try_from(output.stream_position()?).map_err(|_| zip_limit_err())?;
        let data_len = u32::try_from(data.len()).map_err(|_| zip_limit_err())?;
        let name_len = u16::try_from(name.len()).map_err(|_| zip_limit_err())?;
        let crc = crc32(data);
        output.write_all(&0x04034b50u32.to_le_bytes())?;
        for value in [20u16, 0, 0, 0, 0] {
            output.write_all(&value.to_le_bytes())?;
        }
        for value in [crc, data_len, data_len] {
            output.write_all(&value.to_le_bytes())?;
        }
        output.write_all(&name_len.to_le_bytes())?;
        output.write_all(&0u16.to_le_bytes())?;
        output.write_all(name)?;
        output.write_all(data)?;
        central.extend_from_slice(&0x02014b50u32.to_le_bytes());
        for value in [20u16, 20, 0, 0, 0, 0] {
            central.extend_from_slice(&value.to_le_bytes());
        }
        for value in [crc, data_len, data_len] {
            central.extend_from_slice(&value.to_le_bytes());
        }
        for value in [name_len, 0, 0, 0, 0] {
            central.extend_from_slice(&value.to_le_bytes());
        }
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name);
    }
    let start = u32::try_from(output.stream_position()?).map_err(|_| zip_limit_err())?;
    let central_len = u32::try_from(central.len()).map_err(|_| zip_limit_err())?;
    output.write_all(&central)?;
    output.write_all(&0x06054b50u32.to_le_bytes())?;
    for value in [0u16, 0, 5, 5] {
        output.write_all(&value.to_le_bytes())?;
    }
    output.write_all(&central_len.to_le_bytes())?;
    output.write_all(&start.to_le_bytes())?;
    output.write_all(&0u16.to_le_bytes())?;
    output.flush()?;
    output.as_file().sync_all()?;
    output.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}




