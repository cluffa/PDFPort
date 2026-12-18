use chrono::{DateTime, Local};
use clap::{Parser, Subcommand, ValueEnum};
use pdfport_core::{AddFileOptions, DocumentMetadata, Portfolio, ViewMode, serialize_portfolio};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Parser)]
#[command(
    name = "pdfport",
    about = "Inspect, edit, extract, and generate byte-exact Adobe Acrobat PDF Portfolios"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliViewMode {
    Tile,
    Details,
    Hidden,
    Custom,
}

impl From<CliViewMode> for ViewMode {
    fn from(v: CliViewMode) -> Self {
        match v {
            CliViewMode::Tile => ViewMode::Tile,
            CliViewMode::Details => ViewMode::Details,
            CliViewMode::Hidden => ViewMode::Hidden,
            CliViewMode::Custom => ViewMode::Custom,
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Inspect portfolio metadata, schema, folders, files, and optional raw PDF objects
    Inspect {
        file: PathBuf,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        objects: bool,
    },
    /// List files and folders inside a PDF Portfolio
    List { file: PathBuf },
    /// Extract embedded files (all or specific names) from a PDF Portfolio
    Extract {
        file: PathBuf,
        #[arg(short, long, default_value = "extracted")]
        out: PathBuf,
        names: Vec<String>,
    },
    /// Create a new linearized Acrobat-format PDF Portfolio from files or directories
    Create {
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long, value_enum, default_value = "tile")]
        view: CliViewMode,
        #[arg(long)]
        initial: Option<String>,
        /// Keep images in their native format instead of converting them to PDF (default converts images to PDF)
        #[arg(long)]
        no_convert_images: bool,
        inputs: Vec<PathBuf>,
    },
    /// Add one or more files to an existing PDF Portfolio
    Add {
        portfolio: PathBuf,
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(long, default_value_t = 0)]
        folder: i64,
        #[arg(long, default_value = "")]
        desc: String,
        /// Keep images in their native format instead of converting them to PDF (default converts images to PDF)
        #[arg(long)]
        no_convert_images: bool,
        files: Vec<PathBuf>,
    },
    /// Remove one or more embedded files from a PDF Portfolio
    Remove {
        portfolio: PathBuf,
        #[arg(short, long)]
        out: Option<PathBuf>,
        names: Vec<String>,
    },
    /// Rename an embedded file inside a PDF Portfolio
    Rename {
        portfolio: PathBuf,
        #[arg(short, long)]
        out: Option<PathBuf>,
        old_name: String,
        new_name: String,
    },
    /// Create a subfolder inside a PDF Portfolio
    Mkdir {
        portfolio: PathBuf,
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(long, default_value_t = 0)]
        parent: i64,
        name: String,
    },
    /// Verify byte-for-byte parity between two PDF files
    Verify { generated: PathBuf, reference: PathBuf },
}

fn now_pdf_date() -> String {
    format_pdf_date(Local::now())
}

fn format_pdf_date(dt: DateTime<Local>) -> String {
    let offset_secs = dt.offset().local_minus_utc();
    let sign = if offset_secs >= 0 { '+' } else { '-' };
    let abs = offset_secs.abs();
    let oh = abs / 3600;
    let om = (abs % 3600) / 60;
    format!(
        "D:{}{sign}{oh:02}'{om:02}'",
        dt.format("%Y%m%d%H%M%S")
    )
}

fn file_mtime_pdf_date(path: &Path) -> String {
    if let Ok(meta) = fs::metadata(path)
        && let Ok(modified) = meta.modified() {
            let dt: DateTime<Local> = modified.into();
            return format_pdf_date(dt);
        }
    now_pdf_date()
}

fn fresh_metadata() -> DocumentMetadata {
    let now = now_pdf_date();
    let u1 = Uuid::new_v4();
    let u2 = Uuid::new_v4();
    let id1 = Uuid::new_v4().as_simple().to_string().to_uppercase();
    let id2 = Uuid::new_v4().as_simple().to_string().to_uppercase();
    DocumentMetadata {
        creation_date: now.clone(),
        mod_date: now,
        creator: "Adobe Acrobat 26.3.22210".into(),
        producer: "Adobe Acrobat 26.3.22210".into(),
        document_id: format!("uuid:{u1}"),
        instance_id: format!("uuid:{u2}"),
        trailer_id: [id1, id2],
    }
}

fn touch_metadata(meta: &mut DocumentMetadata) {
    meta.mod_date = now_pdf_date();
    meta.instance_id = format!("uuid:{}", Uuid::new_v4());
    meta.trailer_id[1] = Uuid::new_v4().as_simple().to_string().to_uppercase();
}

fn add_path_recursive(
    portfolio: &mut Portfolio,
    path: &Path,
    folder_id: i64,
    desc: &str,
    convert_images_to_pdf: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if path.is_dir() {
        let dir_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Folder");
        let new_fid = portfolio.create_folder(folder_id, dir_name)?;
        let mut entries: Vec<PathBuf> = fs::read_dir(path)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        entries.sort();
        for entry in entries {
            if entry
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.'))
            {
                continue;
            }
            add_path_recursive(portfolio, &entry, new_fid, desc, convert_images_to_pdf)?;
        }
    } else {
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid filename")?;
        let data = fs::read(path)?;
        let dt = file_mtime_pdf_date(path);
        portfolio.add_file_with_options(
            fname,
            data,
            AddFileOptions {
                folder_id,
                description: desc.to_string(),
                creation_date: Some(dt.clone()),
                mod_date: Some(dt),
                deduplicate_stem: true,
                convert_images_to_pdf,
                convert_docx_to_pdf: convert_images_to_pdf,
                unpack_portfolios: true,
            },
        )?;
    }
    Ok(())
}

fn folder_rel_path(portfolio: &Portfolio, folder_id: i64) -> PathBuf {
    let mut parts = Vec::new();
    let mut cur = folder_id;
    while cur != 0 {
        if let Some(f) = portfolio.folders.iter().find(|f| f.id == cur) {
            parts.push(f.name.clone());
            cur = f.parent_id.unwrap_or(0);
        } else {
            break;
        }
    }
    parts.reverse();
    parts.into_iter().collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Inspect {
            file,
            json,
            objects,
        } => {
            let bytes = fs::read(&file)?;
            let inspection = Portfolio::inspect_bytes(&bytes)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&inspection)?);
            } else {
                println!("File: {}", file.display());
                println!(
                    "PDF: {} | Size: {} bytes | Linearized: {} | Objects: {}",
                    inspection.pdf_version,
                    inspection.file_size,
                    inspection.is_linearized,
                    inspection.object_count
                );
                println!(
                    "View: {:?} | Initial: {}",
                    inspection.portfolio.view_mode,
                    inspection
                        .portfolio
                        .initial_document
                        .as_deref()
                        .unwrap_or("(none)")
                );
                println!(
                    "Creator: {} | Created: {} | Modified: {}",
                    inspection.portfolio.metadata.creator,
                    inspection.portfolio.metadata.creation_date,
                    inspection.portfolio.metadata.mod_date
                );
                println!(
                    "Folders ({}): {:?}",
                    inspection.portfolio.folders.len(),
                    inspection
                        .portfolio
                        .folders
                        .iter()
                        .map(|f| format!("{}:{}", f.id, if f.name.is_empty() { "/" } else { &f.name }))
                        .collect::<Vec<_>>()
                );
                println!("\nEmbedded Files ({}):", inspection.portfolio.files.len());
                for f in &inspection.portfolio.files {
                    println!(
                        "  [order={:.0}] [folder={}] {} ({} bytes, {}, MD5={})",
                        f.order,
                        f.folder_id,
                        f.name,
                        f.data.len(),
                        f.mime_type,
                        &f.md5_checksum[..8]
                    );
                }
                if objects {
                    println!("\nRaw PDF Objects ({}):", inspection.raw_objects.len());
                    for o in &inspection.raw_objects {
                        println!(
                            "  {:3} | {:14} | {:20} | {}",
                            o.obj_num, o.location, o.obj_type, o.preview
                        );
                    }
                }
            }
        }
        Commands::List { file } => {
            let bytes = fs::read(&file)?;
            let portfolio = Portfolio::from_bytes(&bytes)?;
            for f in &portfolio.files {
                let rel = folder_rel_path(&portfolio, f.folder_id);
                let display = if rel.as_os_str().is_empty() {
                    f.name.clone()
                } else {
                    format!("{}/{}", rel.display(), f.name)
                };
                println!(
                    "{:<50} {:>10} B  {:<20}  order={:.0}",
                    display,
                    f.data.len(),
                    f.mime_type,
                    f.order
                );
            }
        }
        Commands::Extract { file, out, names } => {
            let bytes = fs::read(&file)?;
            let portfolio = Portfolio::from_bytes(&bytes)?;
            fs::create_dir_all(&out)?;
            let mut count = 0usize;
            for f in &portfolio.files {
                if !names.is_empty()
                    && !names
                        .iter()
                        .any(|n| n == &f.name || n == &f.embedded_key())
                {
                    continue;
                }
                let dir = out.join(folder_rel_path(&portfolio, f.folder_id));
                fs::create_dir_all(&dir)?;
                let target = dir.join(&f.name);
                fs::write(&target, &f.data)?;
                println!("Extracted {} ({} bytes)", target.display(), f.data.len());
                count += 1;
            }
            println!("Extracted {count} file(s) to {}", out.display());
        }
        Commands::Create {
            out,
            view,
            initial,
            no_convert_images,
            inputs,
        } => {
            let mut portfolio = Portfolio {
                view_mode: view.into(),
                metadata: fresh_metadata(),
                ..Portfolio::default()
            };
            for input in &inputs {
                add_path_recursive(&mut portfolio, input, 0, "", !no_convert_images)?;
            }
            if let Some(init) = initial {
                portfolio.initial_document = Some(init);
            }
            let bytes = serialize_portfolio(&portfolio)?;
            fs::write(&out, &bytes)?;
            println!(
                "Created {} ({} bytes, {} file(s))",
                out.display(),
                bytes.len(),
                portfolio.files.len()
            );
        }
        Commands::Add {
            portfolio: path,
            out,
            folder,
            desc,
            no_convert_images,
            files,
        } => {
            let bytes = fs::read(&path)?;
            let mut portfolio = Portfolio::from_bytes(&bytes)?;
            for f in &files {
                add_path_recursive(&mut portfolio, f, folder, &desc, !no_convert_images)?;
            }
            touch_metadata(&mut portfolio.metadata);
            let out_path = out.unwrap_or(path);
            let serialized = serialize_portfolio(&portfolio)?;
            fs::write(&out_path, &serialized)?;
            println!(
                "Saved {} ({} bytes, {} file(s))",
                out_path.display(),
                serialized.len(),
                portfolio.files.len()
            );
        }
        Commands::Remove {
            portfolio: path,
            out,
            names,
        } => {
            let bytes = fs::read(&path)?;
            let mut portfolio = Portfolio::from_bytes(&bytes)?;
            for n in &names {
                portfolio.remove_file(n)?;
            }
            touch_metadata(&mut portfolio.metadata);
            let out_path = out.unwrap_or(path);
            let serialized = serialize_portfolio(&portfolio)?;
            fs::write(&out_path, &serialized)?;
            println!(
                "Saved {} ({} bytes, {} file(s))",
                out_path.display(),
                serialized.len(),
                portfolio.files.len()
            );
        }
        Commands::Rename {
            portfolio: path,
            out,
            old_name,
            new_name,
        } => {
            let bytes = fs::read(&path)?;
            let mut portfolio = Portfolio::from_bytes(&bytes)?;
            portfolio.rename_file(&old_name, new_name)?;
            touch_metadata(&mut portfolio.metadata);
            let out_path = out.unwrap_or(path);
            let serialized = serialize_portfolio(&portfolio)?;
            fs::write(&out_path, &serialized)?;
            println!("Renamed and saved {}", out_path.display());
        }
        Commands::Mkdir {
            portfolio: path,
            out,
            parent,
            name,
        } => {
            let bytes = fs::read(&path)?;
            let mut portfolio = Portfolio::from_bytes(&bytes)?;
            let id = portfolio.create_folder(parent, &name)?;
            touch_metadata(&mut portfolio.metadata);
            let out_path = out.unwrap_or(path);
            let serialized = serialize_portfolio(&portfolio)?;
            fs::write(&out_path, &serialized)?;
            println!("Created folder '{}' (ID={id}) in {}", name, out_path.display());
        }
        Commands::Verify {
            generated,
            reference,
        } => {
            let g = fs::read(&generated)?;
            let r = fs::read(&reference)?;
            let g_sha = format!("{:x}", Sha256::digest(&g));
            let r_sha = format!("{:x}", Sha256::digest(&r));
            println!("Generated: {} bytes | sha256={g_sha}", g.len());
            println!("Reference: {} bytes | sha256={r_sha}", r.len());
            if g == r {
                println!("MATCH: 100% byte-for-byte identical!");
            } else {
                let first = g
                    .iter()
                    .zip(r.iter())
                    .position(|(a, b)| a != b)
                    .unwrap_or(g.len().min(r.len()));
                println!("MISMATCH: first difference at byte offset {first}");
                std::process::exit(1);
            }
        }
    }
    Ok(())
}
