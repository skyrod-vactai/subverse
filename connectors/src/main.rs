use clap::{Parser, Subcommand};
use graph_store::encode_b64;
use kcats::derivation::*;
use kcats::fit;
use kcats::types::container::associative::{Associative, Association};
use kcats::types::container::pipe::p2p as kcats_p2p;
use kcats::types::container::List;
use kcats::types::Item;
use std::future::IntoFuture;
use std::path::PathBuf;
use subverse_connectors::{
    ingest_gutenberg, ingest_wikidata, load_or_create_seed, share_published_dataset,
    GutenbergConfig, PublishReport, WikidataConfig,
};

#[derive(Parser, Debug)]
#[command(name = "subverse-connect", about = "Republish external datasets into Subverse streams and CAS BlobStore")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Republish an English Wikidata JSON dump (+ optional enwiki XML abstracts)
    Wikidata {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        dump: PathBuf,
        #[arg(long)]
        abstracts: Option<PathBuf>,
        #[arg(long)]
        seed: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long, default_value_t = false)]
        full_snapshot: bool,
        #[arg(long, default_value_t = false)]
        serve: bool,
        #[arg(long, default_value = "/ip4/0.0.0.0/tcp/0")]
        listen: String,
    },
    /// Republish Project Gutenberg RDF catalog (+ optional local EPUB mirror)
    Gutenberg {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        rdf: PathBuf,
        #[arg(long)]
        epub_mirror: Option<PathBuf>,
        #[arg(long)]
        seed: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long, default_value_t = false)]
        full_snapshot: bool,
        #[arg(long, default_value_t = false)]
        serve: bool,
        #[arg(long, default_value = "/ip4/0.0.0.0/tcp/0")]
        listen: String,
    },
}

fn print_report(report: &PublishReport) {
    println!("dataset:           {}", report.dataset);
    println!("catalog_stream_id: {}", report.catalog_stream_id);
    println!("catalog_pubkey:    {}", encode_b64(&report.catalog_pubkey));
    println!("shards:            {}", report.shard_streams.len());
    println!("blobs:             {}", report.blobs.len());
    println!(
        "nodes:             upserted={} unchanged={} tombstoned={}",
        report.nodes_upserted, report.nodes_skipped_unchanged, report.nodes_tombstoned
    );
    println!(
        "edges:             upserted={} unchanged={}",
        report.edges_upserted, report.edges_skipped_unchanged
    );
    println!("streams_sealed:    {}", report.streams_sealed);
}

async fn serve_report(db_path: PathBuf, listen_addr: String, report: PublishReport) -> Result<(), String> {
    kcats::config::configure_platform();
    let listen_list: List = vec![listen_addr.fit()].into_iter().collect();
    let cfg: Item = Association::derive_iter([
        (fit!("listen"), listen_list.fit()),
        (fit!("db"), db_path.to_string_lossy().to_string().fit()),
        (fit!("mdns"), false.fit()),
    ])
    .fit();
    let peer_assoc = kcats_p2p::peer_start(cfg)
        .into_future()
        .await
        .map_err(|e| format!("peer_start failed: {e:?}"))?;
    share_published_dataset(&peer_assoc, &report).await?;

    if let Ok(a) = Associative::try_derive(peer_assoc.clone()) {
        if let Some(Item::List(addrs)) = a.get(&fit!("addrs")) {
            for ma in addrs.iter() {
                if let Item::String(s) = ma {
                    println!("listening:         {s}");
                }
            }
        }
    }
    println!("Serving streams & blobs over libp2p (press Ctrl-C to stop)...");
    let _ = tokio::signal::ctrl_c().await;
    let _ = kcats_p2p::peer_stop(peer_assoc).into_future().await;
    Ok(())
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let result: Result<(), String> = match cli.command {
        Commands::Wikidata {
            db,
            dump,
            abstracts,
            seed,
            limit,
            full_snapshot,
            serve,
            listen,
        } => (|| {
            let s = load_or_create_seed(seed.as_deref(), &db)?;
            let report = ingest_wikidata(&WikidataConfig {
                db_path: db.clone(),
                dump_path: dump,
                abstracts_path: abstracts,
                seed: s.0,
                limit,
                full_snapshot,
            })?;
            print_report(&report);
            Ok((db, listen, report, serve))
        })()
        .and_then(|(db, listen, report, serve)| {
            if serve {
                tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(serve_report(db, listen, report))
                })
            } else {
                Ok(())
            }
        }),
        Commands::Gutenberg {
            db,
            rdf,
            epub_mirror,
            seed,
            limit,
            full_snapshot,
            serve,
            listen,
        } => (|| {
            let s = load_or_create_seed(seed.as_deref(), &db)?;
            let report = ingest_gutenberg(&GutenbergConfig {
                db_path: db.clone(),
                rdf_path: rdf,
                epub_mirror,
                seed: s.0,
                limit,
                full_snapshot,
            })?;
            print_report(&report);
            Ok((db, listen, report, serve))
        })()
        .and_then(|(db, listen, report, serve)| {
            if serve {
                tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(serve_report(db, listen, report))
                })
            } else {
                Ok(())
            }
        }),
    };

    if let Err(err) = result {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}
