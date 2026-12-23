# gui2proof pipeline — C4 system design

Status: design post and live tile input, 2026-12-23.
This post describes the gui2proof service. The same post is the source for
the `gui2proof-pipeline` tile. Each diagram is rendered from the PlantUML
blocks below.

## 1. Goal

Turn a proof run into a recording that other agents can read.

The service does five jobs:

1. Run a source under capture layers.
2. Record the semantic trace and the raw execution trace.
3. Prove the trace maps to a reference trace and back.
4. Store the recording through storage plugins.
5. Host the recording and its metadata in shmem and a graph store.

## 2. C4 level 1 — System context

```plantuml
@startuml C4_Level_1_Context
skinparam backgroundColor #FFFFFF
skinparam shadowing false
skinparam defaultFontName sans-serif
skinparam rectangle {
  BackgroundColor #438DD5
  FontColor #FFFFFF
  BorderColor #3C7FC0
  RoundCorner 0
}
skinparam cloud {
  BackgroundColor #8C8C8C
  FontColor #FFFFFF
  BorderColor #6F6F6F
}
skinparam database {
  BackgroundColor #1168BD
  FontColor #FFFFFF
  BorderColor #0B4884
}

actor "Engineer / Agent" as user
rectangle "Kant Pastebin\n:8090\nPosts, live tiles, raw source" as pastebin
rectangle "gui2proof service\nRust / Axum :8404\nRuns proofs, records full traces,\nstores and hosts recordings" as g2p
cloud "Subjects to prove\nRust wrangler runner, original\nwrangler + webpack, cf-runtime,\ncf-client, live tiles, URLs" as subjects
cloud "Capture layer\nzkperf eBPF, perf stat,\nregister snapshots" as capture
database "Storage plugins\nlocal runs, pastebin, IPFS,\nnora, shmem" as storage
database "Shmem pools\nIPLD CAR ring buffer" as shmem
database "Graph store\nOxigraph over shmem N-Triples" as graph

user --> pastebin : reads and edits the design post
user --> g2p : POST /api/runs
pastebin <--> g2p : source plugin pastebin / tile2proof
g2p --> subjects : run source plugin
subjects --> capture : traced execution
g2p --> capture : start and stop monitors
g2p --> storage : store recording
g2p --> shmem : metadata block
g2p --> graph : node and edge triples
graph --> g2p : query nodes and edges
g2p --> pastebin : live recording tile
@enduml
```

## 3. C4 level 2 — Containers

```plantuml
@startuml C4_Level_2_Containers
skinparam backgroundColor #FFFFFF
skinparam shadowing false
skinparam defaultFontName sans-serif
skinparam nodeBackgroundColor #F5F7FA
skinparam nodeBorderColor #6B7C93
skinparam nodeFontColor #1A1A1A
skinparam componentBackgroundColor #438DD5
skinparam componentFontColor #FFFFFF
skinparam componentBorderColor #3C7FC0
skinparam databaseBackgroundColor #1168BD
skinparam databaseFontColor #FFFFFF
skinparam databaseBorderColor #0B4884
skinparam queueBackgroundColor #1168BD
skinparam queueFontColor #FFFFFF

node "gui2proof service :8404" {
  component "Host API\n/api/runs\n/recordings/<id>" as api
  component "Source plugin registry\ncf-wrangler, cf-runtime,\ncf-client, pastebin,\ntile2proof, delegated" as sources
  component "Run executor" as runner
  component "Capture harness\nsudo -n ebpf_monitor,\nzkperf-regs-record, perf stat" as cap
  component "Trace normalizer\nseq, op, detail, tag" as norm
  component "Trace-map checker\nbijection + round trips" as tmap
  component "Recording writer\nmanifest.json, sha256 id" as rec
  component "Proof generator\nchecks -> Lean 4 theorem" as proof
  component "Storage dispatcher" as store
}

database "Shmem pastes pool\n:8153\n@ipld_car_shmem_data3_pastes" as shmem
database "Graph store\ncontent/nt/ N-Triples\nSPARQL over Oxigraph" as graph
database "Local store\nruns/<name>/" as local
queue "Pastebin posts\n:8090" as pastebin
queue "IPFS / CAR\nipfs-core" as ipfs
queue "nora store" as nora

sources --> runner : selected source
runner --> cap : spawn traced process
cap --> norm : raw events and monitors
norm --> tmap : trace A and trace B
tmap --> rec : map proof + events
norm --> rec : canonical trace
rec --> proof : checks
proof --> rec : compile result
rec --> store : manifest and files
store --> local : always
store --> pastebin : upload + reply post
store --> ipfs : CAR and CID
store --> nora : cargo store
rec --> shmem : metadata block
rec --> graph : RDF triples
shmem --> graph : sparql --content
api --> runner : start run
api --> local : list and fetch recordings
graph --> api : live pipeline view
@enduml
```

## 4. C4 level 3 — Components of a recording

```plantuml
@startuml C4_Level_3_Recording
skinparam backgroundColor #FFFFFF
skinparam shadowing false
skinparam defaultFontName sans-serif
skinparam componentBackgroundColor #438DD5
skinparam componentFontColor #FFFFFF
skinparam componentBorderColor #3C7FC0
skinparam databaseBackgroundColor #1168BD
skinparam databaseFontColor #FFFFFF
skinparam databaseBorderColor #0B4884

component "manifest.json\nrecording id = sha256(manifest)\nsource, capture, checks,\nartifacts, storage, errors" as manifest
component "trace.json\nsemantic trace:\nseq, op, detail, tag" as trace
component "trace-map.json\nA <-> B map,\nbijection, round trips" as map
component "summary.json\nzkperf summary:\npids, capture_ok, totals" as summary
component "checks.json\ngui2proof check list" as checks
component "proof.lean + compile log\nLean 4 theorem" as lean

database "monitors/pid-*/\nebpf.json\nperf.txt\nregs.jsonl\nlogs" as monitors
database "artifacts/\nbundle.json\ndist/worker.js\nstdout.log\nstderr.log" as artifacts
database "storage records\nlocal uri\npaste id / cid\nIPFS cid\nnora path" as stored

manifest --> trace : names + sha256
manifest --> map : optional
manifest --> summary : names + sha256
manifest --> checks : names + verdicts
manifest --> lean : theorem result
manifest --> monitors : names + sha256
manifest --> artifacts : names + sha256
manifest --> stored : one entry per plugin
trace --> map : compared with reference
checks --> lean : all_passed guard
@enduml
```

## 5. Pipeline run — sequence

```plantuml
@startuml Pipeline_Run_Sequence
skinparam backgroundColor #FFFFFF
skinparam shadowing false
skinparam defaultFontName sans-serif
skinparam sequenceMessageAlign center
skinparam participantBackgroundColor #438DD5
skinparam participantFontColor #FFFFFF
skinparam participantBorderColor #3C7FC0

actor "Engineer / Agent" as user
participant "Pastebin :8090" as pb
participant "gui2proof :8404" as svc
participant "Source plugin" as src
participant "Capture harness" as cap
participant "Trace + proof" as tp
participant "Storage plugins" as st
participant "Shmem + graph" as graph

user -> pb : post design (this paste)
pb -> pb : detect kant-tile/1 mount
user -> svc : POST /api/runs {source, inputs, store}
svc -> src : run(inputs, workdir, capture)
src -> cap : spawn subject under monitors
cap -> cap : eBPF, perf stat, regs snapshots
cap --> src : monitors/pid-* files + stdout/stderr
src --> svc : trace events + artifacts
svc -> tp : normalize trace, check map A <-> B
tp --> svc : map proof + check list
svc -> tp : render and compile Lean theorem
tp --> svc : proof result
svc -> svc : write manifest.json + sha256 id
svc -> st : put(manifest, files)
st --> svc : local uri, paste post, ipfs cid, nora path
svc -> graph : put metadata block in shmem pastes pool
svc -> graph : put RDF triples under content/nt/
svc --> user : recording id, URLs, graph node
user -> pb : open /tile/gui2proof-pipeline
pb -> graph : SPARQL: live sources, storages, last recording
graph --> pb : rows
pb --> user : C4 tile with live status
@enduml
```

## 6. Recording model

A recording is one immutable directory plus one manifest.

| File | Meaning |
| --- | --- |
| `manifest.json` | id = SHA-256 of the sorted manifest; source, capture, checks, artifacts, storage, errors |
| `trace.json` | semantic trace: ordered `(seq, op, detail, tag)` events |
| `trace-map.json` | A to B map, B to A map, bijection flag, both round-trip flags |
| `summary.json` | zkperf summary: pids, `capture_ok`, aggregate counters |
| `checks.json` | gui2proof check list (`id`, `what`, `verdict`, `evidence`) |
| `proof.lean` | Lean 4 theorem generated from the checks |
| `monitors/pid-*/` | `ebpf.json`, `perf.txt`, `regs.jsonl`, logs |
| `artifacts/` | build outputs, `stdout.log`, `stderr.log` |

The full trace is two traces joined by run side and pid:

- **Semantic trace** — what the trace map compares.
- **Execution trace** — the monitor files and raw logs.

## 7. Metadata in shmem and the graph store

Shmem uses the existing pools. The pastes pool is on
`@ipld_car_shmem_data3_pastes` (HTTP `:8153`).

| Shmem path | Content |
| --- | --- |
| `pastebin/<paste cid>` | the design post, written by the pastebin |
| `gui2proof/pipeline/design` | pipeline metadata JSON: post id, cid, tile, sources, storage plugins, last recording |
| `gui2proof/recording/<id>` | recording manifest summary for one run |
| `content/nt/gui2proof-pipeline.nt` | N-Triples graph of the design and runs |

The graph store is the `letta-ipld-memory sparql --content` path. It loads
blocks whose path starts with `content/nt/` into an in-memory Oxigraph store.

Graph triples (prefix `g2p:` = `https://freebuff2.example/gui2proof/`):

```turtle
<g2p:service> <rdf:type> <c4:Container> .
<g2p:service> <g2p:port> ":8404" .
<g2p:service> <g2p:hasSource> <g2p:source/cf-wrangler> .
<g2p:service> <g2p:hasSource> <g2p:source/cf-runtime> .
<g2p:service> <g2p:hasStorage> <g2p:storage/local> .
<g2p:service> <g2p:hasStorage> <g2p:storage/pastebin> .
<g2p:service> <g2p:hasStorage> <g2p:storage/shmem> .
<g2p:source/cf-wrangler> <g2p:records> <g2p:trace/7-events> .
<g2p:trace/7-events> <g2p:mappedTo> <g2p:trace/node-wranglerjs> .
<g2p:recording/2026-12-23> <rdf:type> <g2p:Recording> .
<g2p:recording/2026-12-23> <g2p:fromSource> <g2p:source/cf-wrangler> .
<g2p:recording/2026-12-23> <g2p:bijection> "true" .
```

Query example (verified with `letta-ipld-memory sparql --content
--content-prefix content/nt/gui2proof-pipeline.nt`):

```sparql
SELECT ?source WHERE {
  ?service <https://freebuff2.example/gui2proof/hasSource> ?source .
}
```

Note: the `sparql --content` loader prefixes every subject IRI with
`urn:nt:<block path>:`. Query by predicate and object as above, or include
that prefix when a query joins two triples on a subject.

## 8. Feedback loop: design to reality

1. Post or edit this design as a paste.
2. The `gui2proof-pipeline` tile renders every PlantUML block in this paste.
3. Run the service: `POST /api/runs` with a source plugin.
4. The run writes a recording and stores its metadata in shmem and graph.
5. The tile queries the graph and marks each box live or planned.
6. Tweak the PlantUML in a reply post and mount the tile on the reply.

The tile stays a view. The recording and the graph are the evidence.

## 9. Build steps

| Step | State |
| --- | --- |
| Trace map proof in Rust (`cf-runtime trace-map`) | done, 7/7 events, bijection true |
| zkperf capture script (`cf-wrangler-zkperf`) | done, `capture_ok` true for both sides |
| Recording manifest and sha256 id | in this design, not built |
| Source plugin registry and `POST /api/runs` | in this design, not built |
| Storage plugins: local, pastebin, IPFS, nora, shmem | local and pastebin paths exist |
| Shmem metadata + graph triples | written for this design post |
| Live tile on the recording graph | this tile, first version |

## 10. Links

- Service design note: `fast/docs/gui2proof-service.md`
- Trace map proof: `fast/docs/cf-runtime.md` section 7
- Tile source: `freebuff2/tools/gui2proof-pipeline-tile.py`

LIVE TILE MOUNT DOCUMENT
------------------------
This JSON is the kant-tile/1 mount document embedded in this paste.
The pastebin renders the tile from it and keeps the design as source text.

{
  "protocol": "kant-tile/1",
  "name": "gui2proof-pipeline",
  "title": "gui2proof pipeline \u2014 C4 system design (live)",
  "version": "0.1.0",
  "description": "Renders the C4/PlantUML design post and reads pipeline metadata from the pastes shmem pool.",
  "provider": {
    "kind": "exec",
    "command": [
      "/usr/bin/python3",
      "/home/mdupont/projects/freebuff2/tools/gui2proof-pipeline-tile.py",
      "--paste",
      "20261223_165456_gui2proof_pipeline_c4_system_design_rev_2_enqzssyhpklh",
      "--shmem",
      "gui2proof/pipeline/design"
    ],
    "timeout_ms": 120000
  },
  "tags": [
    "gui2proof",
    "c4",
    "plantuml",
    "pipeline",
    "trace",
    "recording",
    "shmem",
    "graph"
  ],
  "source": "paste:20261223_165456_gui2proof_pipeline_c4_system_design_rev_2_enqzssyhpklh"
}
