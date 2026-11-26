# Shared filesystem for a swarm: candidates (research, 2026-11-26)

Research for the backlog item "Shared filesystem for a swarm, with the history of every file"
([BACKLOG.md](../BACKLOG.md)). This was desk research only. Official docs and vendor posts were read on 2026-11-26.
Nothing was signed up for, mounted or paid for. Speed and price figures are the vendors' own claims unless a line says
otherwise. Sources are listed at the end.

## Short answer

- **The product Michał remembers is most likely Mesa** (mesa.dev, YC S24). Mesa calls itself "a versioned filesystem
  for agents" and opened a private beta on 2026-04-28. It is built on Jujutsu (jj). It mounts as an ordinary directory,
  keeps every change, and gives each sandbox a short-lived token that lists the repositories the sandbox may read or
  write. The other YC company in this space is **Archil** (YC F24). Archil is the S3-backed disk that the "Agent
  platform 2027" document named.
- **Try Mesa first.** It is the only candidate that covers all three asks: one mount shared by many machines, history
  with checkout, and write rules. Its docs include an E2B setup guide.
- **Try Archil second.** It is the most mature shared mount, and E2B's own docs list it. Checkpoints and branches of a
  whole disk take tens of milliseconds. The gaps: we would have to take the checkpoints ourselves (nothing is versioned
  automatically), a token gives access to the whole disk, and mounting from E2B or Docker needs the $10-a-month plan.
- **Measure both against a baseline that uses no product.** In the baseline, the daemon serves a git (or jj) remote.
  Each machine clones it into its own disk, and a server-side hook enforces path rules per label. Anthropic's C
  compiler run coordinated 16 agents this way. A product is only worth the dependency if it beats the baseline on
  something: a live shared view, no push and pull, or speed.
- **Two findings matter whatever we pick:**
  1. **Our Docker machines cannot mount anything today.** Every candidate's mount is either FUSE or NFS. Both need the
     `/dev/fuse` device and the `CAP_SYS_ADMIN` capability, and `ooz-world-docker` starts containers with neither.
     E2B sandboxes can mount: commands can run as root, and `/dev/fuse` exists there.
  2. **Forks and sleep copy a live mount client.** An E2B fork with memory copies the mount program into every copy,
     together with its cache, its unsent writes and its token. The safe rule: the daemon unmounts (which flushes the
     writes) before a freeze or a fork, and mounts again after a restore or a wake. Mesa tokens expire after at most 4
     hours, so a long-lived agent has to remount on wake in any case. E2B's own Volumes cannot be added to a fork at all.

## What we need (the yardstick)

From the backlog item:

1. **A mount on every backend**, next to each machine's own disk (E2B and Docker first).
2. **History and checkout**: every file keeps its history, any version can be checked out, and each version has an ID
   that a node can record (the backlog's "node and shared filesystem" question).
3. **Write rules per label or session**: which path prefixes each one may write, and who may rewrite history.
4. **Many writers at once** without silently losing writes.
5. **Cheap and simple enough** for swarms of $1 agents, with a license and a vendor we can live with.

Terms used below:

- **FUSE** (filesystem in user space): a program inside the machine serves the directory. It needs `/dev/fuse` and the
  right to call `mount`.
- **NFS / 9P**: network filesystem protocols. A remote server holds the files, and the machine's kernel mounts them.
  Mounting also needs the right to call `mount`.
- **Copy-on-write (CoW) branch**: a new writable copy that shares unchanged data with its source, so making one is
  instant and nearly free.
- **Checkpoint / snapshot**: a frozen, named state that can be read or branched later.

Grades, as the task asked:

- **Buyable**: a plan you can use now. A "beta" label is noted where the vendor uses one.
- **Gated preview**: the product exists but access is by request. For planning, treat it as "announced only".
- **OSS**: open source that we can host ourselves.
- **Research code**: papers or prototypes.

## Comparison

### Fit for ooz

| Candidate | What it is | Mount in E2B | Mount in ooz Docker today | History and checkout | Write rules | Two writers on one file | Grade |
|---|---|---|---|---|---|---|---|
| **Mesa** (YC S24) | hosted versioned filesystem on jj | FUSE; Mesa documents the E2B setup | no (FUSE); SDK "app mount" without POSIX | yes: changes (like commits) and bookmarks (like branches); mount any change | per repository, read-only or read-write, in a token (4 h max) | keeps both sides with conflict markers | buyable, private beta |
| **Archil** (YC F24) | hosted POSIX disk with an SSD cache in front of S3 | FUSE; in E2B's own docs | no; or mount on the host and bind in | whole-disk checkpoints and branches, taken on request; cannot delete them yet | token covers the whole disk; `archil checkout <path>` locks a path for one client | last write wins | buyable; external mounts on paid plans |
| **Tensorlake Cloud Volumes** | hosted versioned filesystem | `tl fs mount` (mechanism not stated) | unknown | automatic checkpoints about every second (recent window kept), permanent snapshots, read-only mounts pinned to a snapshot | read-only or read-write per mount inside Tensorlake sandboxes; mounts elsewhere are read-write only | different paths merge; same path, last write wins | buyable |
| **Cloudflare Artifacts** (+ ArtifactFS) | git repositories as a service | git clone, or ArtifactFS (FUSE) as a lazy working tree | git clone works; ArtifactFS no | full git history | read or write token per repository | git: explicit merge on push | buyable (beta, billed since 2026-11-19); ArtifactFS OSS beta |
| **lakeFS** (+ Everest mount) | git-like branches over object storage | Everest FUSE, shown on E2B by lakeFS | no | commits per branch; any commit readable | role-based rules in the paid editions only | changes stay local until commit, then merge | OSS server; mount is enterprise |
| **Tigris** (+ TigrisFS) | S3 storage with bucket snapshots and forks | TigrisFS (FUSE) | no | whole-bucket snapshots, read through the API; forks | keys per bucket; IAM policies (prefix scope not verified) | last write wins (S3) | buyable; TigrisFS OSS |
| **JuiceFS** | open-source POSIX filesystem on S3 plus a metadata database | FUSE | no | none built in; `juicefs clone` copies a directory cheaply; trash keeps deleted files N days | POSIX permissions only (open-source edition); subdirectory and read-only tokens (Enterprise) | POSIX, close-to-open | OSS; buyable cloud |
| **ZeroFS** | open-source filesystem on S3, served over NFS and 9P | kernel NFS or 9P client (not verified on E2B) | no | named checkpoints | POSIX only | one server orders all writes | OSS (AGPL) |
| **Turso AgentFS** | one SQLite file per agent: files, key-value store, tool-call log | FUSE, or NFS from a server | no | every operation logged; a snapshot is a copy of the file | none | one writer per file | OSS beta |
| **Amazon S3 Files** | NFS over S3, built on EFS | no (AWS VPC only) | no | every change becomes an S3 object version after 60 s without writes | IAM and access points | S3 wins; the file's version moves to lost+found | buyable, AWS only |
| **Plain S3 mounts** (Mountpoint, rclone, s3fs, goofys, gcsfuse) | generic FUSE over a bucket | FUSE; E2B documents s3fs and gcsfuse | no | object versioning on S3 and GCS; not on R2 | IAM prefix policies per key | last write wins, no locks | OSS |
| **Blaxel Agent Drive** | shared drive for Blaxel sandboxes | Blaxel only | n/a | none described | label rules with a path, at most 3 per drive | concurrent read-write; rules not described | gated preview |
| **Vercel Drives** | drive for Vercel sandboxes | Vercel only | n/a | read-only drive snapshots | one read-write mount at a time | single writer | buyable, Vercel only |
| **Daytona Volumes** | FUSE on S3 for Daytona sandboxes | Daytona only | n/a | none | `subpath` per sandbox | not described | buyable (free) |
| **Modal Volumes** | volume for Modal containers | Modal only | n/a | none | none | last write wins; explicit commit and reload | buyable |
| **E2B Volumes** | E2B's own network volume | only at sandbox creation, not on a fork | n/a | none | permission bits not enforced | locking can hang | gated preview |
| **Baseline: git or jj remote on the daemon** | no product | clone into the machine's own disk | yes | full | server hook checks paths per label | explicit merge or conflict | OSS, free |

### Price, speed, license

| Candidate | List price | Speed (vendor claim) | License | Maturity |
|---|---|---|---|---|
| Mesa | free tier: 50 GB, 1,000 repos, 200 GB/month egress; then $0.20/GB-month; reads through the mount free | none published; "within seconds" between mounts | closed service | private beta since 2026-04; CLI 0.46.0 |
| Archil | Free plan has no external mounts; Developer $10/month minimum; active data $0.20/GiB-month; $0.07/GB leaving Archil | mount 50 ms, 4 KiB read miss 0.5 ms, durable 4 KiB write 2 ms, checkpoint 13 ms, branch 33 ms (p50, same AWS region, 2026-10-27) | closed service; BYOC option | GA; regions: three AWS, one GCP |
| Tensorlake | Free, prepaid credits, or Pro $250/month; snapshot storage $0.07/GB-month; volume rate not found | autosave replicates in about 1 s (5 s max while writing) | closed service | paid plans; volume maturity unknown |
| Cloudflare Artifacts | Workers Paid; 10k operations/month, then $0.15 per 1,000; 1 GB, then $0.50/GB-month | none | service closed; ArtifactFS Apache-2.0 | beta since 2026-04-16; 1 GB per repo, 64 MiB per push |
| lakeFS | OSS free; Cloud and Enterprise priced on request | none | Apache-2.0 (server) | mature; mount by request |
| Tigris | $0.02/GB-month, no egress fees, 5 GB free | none | service closed; TigrisFS Apache-2.0 | GA |
| JuiceFS | OSS free; Cloud metadata service $0.02/GiB-month plus your bucket | depends on the metadata database's round trip | Apache-2.0 | mature (14.8k GitHub stars) |
| ZeroFS | free (AGPL) or commercial | none | AGPL-3.0 or commercial | active; Jepsen and xfstests in CI |
| Turso AgentFS | free; Turso Cloud for sync | none | MIT (README) | beta |
| Amazon S3 Files | storage on the fast layer, access fees, plus S3 (rates not verified) | about 1 ms for active data | AWS service | GA 2026 |
| Plain S3 mounts | bucket price | depends on the bucket | Mountpoint, TigrisFS, gcsfuse: Apache-2.0; rclone: MIT; s3fs: GPL-2.0 | mature |

## Candidates

### Mesa (YC S24): a versioned filesystem on jj. Try first.

- **What it is:** a hosted store in which each **repository** is a folder with its own history and permissions. The
  version model is Jujutsu (jj) and stays compatible with Git: a **change** is like a commit, a **bookmark** is like a
  branch, and changes form a graph that can be branched, merged, rebased and reverted. Mesa also syncs with GitHub.
- **Mount:** the `mesa mount` CLI (Linux only) serves a FUSE mount. A layout file names the repositories and the path
  each one appears at. Mesa's E2B guide installs `fuse3`, enables `user_allow_other`, makes `/dev/fuse` writable as
  root, then runs `mesa mount --daemonize`. There are also guides for Daytona, Modal, Blaxel, Freestyle, Vercel,
  Sprites, Superserve and Cloudflare. Without FUSE, the TypeScript and Python SDKs offer an in-process "app mount" with
  an emulated bash. That does not help an agent that runs real programs.
- **History and checkout:** a mount points at one change, usually through a bookmark such as `main`. Writes amend that
  change in place. To keep a version you create a new change on top. Mesa's own advice is one bookmark per session
  (`session/<id>`) and one new change per prompt. Any change can be mounted, or read through the API. The diff API
  covers files up to 1 MB. Every commit records an ordered list of authors, for example the person a session belongs
  to followed by the agent.
- **Write rules:** an access token is minted from a layout. It reaches only the repositories in that layout, each one
  marked `ro` or `rw`. Tokens are signed locally with a private key that never enters the sandbox. They live 15
  minutes by default and 4 hours at most, are not refreshed, and a mount keeps one token for its whole life. The rules
  apply per repository, not per path inside one. A per-label path prefix therefore becomes a repository per prefix.
  Several repositories can be mounted side by side in one layout.
- **Many writers:** mounts on the same change see each other's writes "in real time", within seconds by Mesa's
  account. When two edits race within the same second, Mesa keeps both sides in the file with jj conflict markers
  instead of picking one. Separate changes per session avoid races altogether.
- **Price and maturity:** see the table. Storage is billed on deduplicated file contents; history metadata is not
  billed. Mesa states no rate limits. The service is closed. The `mesa-dot-dev` GitHub organization has public
  repositories named `jj` and `fuser` and an examples repository, but the filesystem client is not public. The homepage still says private beta with a waitlist, while the quickstart
  sends you to create an account at app.mesa.dev, so whether we can get access without waiting is unclear.
- **For ooz:** the closest match to the backlog item. A node can record a change ID. A session's bookmark can serve as
  its branch. Publishing a result means moving a bookmark or merging. The gaps:
  - write rules apply per repository, not per path;
  - the 4-hour token limit forces a remount for long-lived agents;
  - the company is small, the service is closed, and it is still in beta.

### Archil (YC F24): an S3-backed shared disk with checkpoints and branches. Try second.

- **What it is:** a POSIX disk with Archil's SSD cache in front of S3, GCS or R2. The data lives in an Archil-managed
  bucket or in your own. The founder is Hunter Leath, formerly of Amazon's EFS team; the company launched as Regatta
  Storage.
- **Mount:** `archil mount` (FUSE, needs `libfuse2`). E2B's docs have an Archil page: install the CLI in the template,
  then mount as root with a token scoped to one disk. For Docker, Archil offers two routes. One: give the container
  `/dev/fuse`, `SYS_ADMIN` and, on AppArmor hosts, `apparmor:unconfined`. Two: mount on the host and bind the path
  into the containers with `rslave` propagation. There is also a Kubernetes CSI driver, an S3 API to every disk, and
  SDKs.
- **Three mount modes:**
  - *exclusive*: one writer, any number of readers;
  - *shared*: read-only until a client calls `archil checkout <path>`;
  - *conditional*: anyone may write anywhere another client has not checked out, at network-filesystem speed. This is
    the mode Archil recommends for agents.

  A write is durable once `fsync` returns, and other clients see it the next time they open the file. Directory
  listings can lag, so Archil recommends announcing a hand-off through the orchestrator and calling
  `archil invalidate-cache` on the reader.
- **History and checkout:** a checkpoint is a named, frozen state of the whole disk (13 ms). A branch is a writable
  copy started from a checkpoint (33 ms); you mount it with `--branch`. This works like git commits and branches, but
  for the whole disk and only when you ask. Nothing is versioned automatically. Old versions of a single file are
  reached by branching from a checkpoint. Checkpoints and branches cannot be deleted yet, and disks on your own bucket
  cannot be checkpointed below the Enterprise plan.
- **Write rules:** a disk token grants the whole disk, including every branch and checkpoint. Archil says plainly that
  neither POSIX permissions nor branches are a security boundary. `archil checkout <path>` gives one client exclusive
  write access to a path, and the others get `EROFS`. That works as a coordination rule inside one swarm. It is not a
  per-label policy enforced by the server. A client killed while holding a checkout keeps the path locked until
  someone forces it free.
- **Price and maturity:** generally available, with published latency numbers, a consistency page, and a benchmark
  page against EFS, JuiceFS, S3 Files and Mountpoint (measured by Archil). Mounting from E2B, Daytona or our own
  servers counts as an "external mount", which the Free plan excludes. A spike therefore needs the Developer plan: a
  $10 monthly minimum, plus $0.07/GB for data leaving Archil. Public regions: AWS us-east-1, us-west-2, eu-west-1 and
  GCP us-central1.
- **For ooz:** the best "one disk for the swarm" today. History becomes our job: take a checkpoint at every session
  stop, and record the checkpoint name in the node. Write rules stay cooperative.

### Tensorlake Cloud Volumes: a versioned filesystem with automatic checkpoints. The reserve.

- **What it is:** Tensorlake sells microVM sandboxes. Cloud Volumes are its versioned directories, and its docs say
  they work "on any sandbox provider". Tensorlake also hosts Git repositories that mount the same way.
- **Mount:** `tl fs mount <name> <path>` on Linux or macOS ("Linux needs no setup"). The docs do not say whether this
  is FUSE. Inside Tensorlake sandboxes, volumes attach at boot or to a running sandbox.
- **History and checkout:** writes autosave. Changes settle and reach the server in about 1 s (5 s at most while
  writing). The server keeps these autosave checkpoints for a bounded recent window. A permanent snapshot is kept until
  deleted. A read-only mount can be pinned to a snapshot, and "time travel" restores an earlier state.
- **Many writers:** one shared timeline. The server orders the updates and rebases each one onto the current state.
  Changes to different paths merge; on the same path the last write wins.
- **Write rules:** read-only or read-write per mount, enforced in three places inside Tensorlake sandboxes. Mounts
  outside Tensorlake sandboxes are read-write only. Credentials are scoped to one filesystem. No path rules.
- **For ooz:** history is automatic, which neither Mesa nor Archil gives. The weak spots: write rules exist only inside
  Tensorlake's own sandboxes, and the mount mechanism and the volume price are not documented. Keep it in reserve if
  Mesa's beta gate or its per-repository rules get in the way.

### Cloudflare Artifacts and ArtifactFS: git repositories for agents

- **What it is:** a service that creates Git repositories on demand, each with its own remote URL, tokens and durable
  storage. You reach it through a Workers binding, a REST API, or plain `git` over HTTPS. Forks are cheap. ArtifactFS
  is an open-source FUSE driver (Go, Apache-2.0, beta) that mounts any Git repository as a working tree. It fetches
  file contents lazily and keeps writes in a local overlay.
- **What it gives:** full Git history and checkout, with read or write tokens per repository. It does not give a live
  shared directory: machines share by committing and pushing. Limits: 1 GB per repository (repositories made after
  2026-09-29), 64 MiB per push, 32 MiB per file.
- **For ooz:** a hosted form of the git baseline. Worth it only if we do not want to run the git server ourselves.
  Cloudflare says it uses Artifacts itself to keep the state of agent sessions.

### lakeFS with the Everest mount: branches over object storage

- **What it is:** an open-source server (Apache-2.0) that adds branches, commits and merges on top of S3, GCS or Azure
  storage. It has an S3-compatible gateway.
- **Mount:** Everest mounts a branch over FUSE or NFS and can write since version 0.2.0. Writes stay local until
  `everest commit`. lakeFS published an example on 2026-07-08 that mounts a branch in an E2B sandbox and commits after
  every phase of an agent run. Everest is available "by contacting the lakeFS team", so it is not open source.
- **Write rules:** role-based rules exist in lakeFS Cloud and Enterprise. Rules per object, based on its metadata,
  came in the summer 2026 release, also paid only.
- **For ooz:** a mature versioning model, but the two parts we need (the mount and the rules) are behind sales. An
  open-source alternative would be an ordinary S3 FUSE mount, such as rclone, against the lakeFS S3 gateway at
  `repo/branch/`, with commits at session stop. We have not verified that.

### Tigris with TigrisFS: S3 with bucket snapshots and forks

- **What it is:** S3-compatible storage with no egress fees. Buckets created with snapshots enabled support instant
  read-only snapshots and instant copy-on-write forks of the whole bucket. Tigris writes, for example, about forking a
  50 GB bucket 50 times for 50 agents while paying for about one copy. TigrisFS is an open-source FUSE driver
  (Apache-2.0) based on GeeseFS and goofys.
- **History and checkout:** whole-bucket snapshots, read through the API or forked. Mounting a snapshot directly was
  not found. Write rules: keys per bucket with roles, plus IAM policies; whether a policy can be scoped to a prefix was
  not verified. Two writers on one object: last write wins, as on S3.
- **For ooz:** a good fit for "a private copy of the data per branch". It is weak for "one live shared disk"
  (S3-style mounts have no locks), and its history is per bucket, not per file.

### JuiceFS: an open-source POSIX filesystem on S3

- **What it is:** a mature POSIX filesystem (Apache-2.0). File data goes to any object store, and metadata goes to
  Redis, Postgres, MySQL, TiKV or SQLite. Many clients can mount it at once, with close-to-open consistency (a reader
  sees a file's new contents once the writer has closed it). The client is FUSE. It also offers an S3 gateway, WebDAV
  and a Kubernetes CSI driver.
- **History:** the open-source edition has no snapshots or branches. `juicefs clone` makes a metadata-only
  copy-on-write copy of a file or directory, which could serve as a home-made snapshot at session stop (atomic for
  files, not for directories). The trash keeps deleted files, and the pieces replaced by overwrites, for a set number
  of days.
- **Write rules:** POSIX permissions and ACLs only, which mean little when agents run as root. The Enterprise edition
  adds client tokens limited to a subdirectory and read-only access.
- **For ooz:** the self-hosted option the 2027 document named. We would run the metadata database within a short
  round trip of every backend and build history and write rules ourselves. That is real infrastructure work for one
  feature.

### ZeroFS: an open-source filesystem on S3, served over NFS and 9P

- One server process stores files and metadata in a bucket and serves them over NFS, 9P and NBD (a network block
  device). It has a standby for failover, read-only replicas, named checkpoints, and mandatory encryption. Every write
  goes through the single leader process.
- It needs a kernel NFS or 9P client in each machine. E2B's kernel was not checked, and Docker would need
  `SYS_ADMIN`. The AGPL is a concern if ooz ever ships it.

### Turso AgentFS: one SQLite file per agent

- A filesystem, a key-value store and a log of tool calls, all in one SQLite file (MIT, beta). It mounts over FUSE on
  Linux and NFS on macOS, can serve itself over NFS (`agentfs serve nfs`), and syncs to Turso Cloud. It lays a
  copy-on-write layer over a base directory. A snapshot is a copy of the file.
- It is built for one agent's isolated, audited workspace, not for one disk with many writers. That is closer to what
  ooz already gives each machine than to the swarm disk.

### Amazon S3 Files: NFS over S3 with a version per change

- AWS's 2026 service, built on EFS. It mounts a bucket or prefix over NFS 4.1/4.2 from EC2, Lambda, EKS or ECS inside
  a VPC. It requires S3 Versioning. A change written through the filesystem becomes a new object version after 60
  seconds without writes, and a delete becomes a delete marker. So per-file history and checkout come free (through
  `GetObjectVersion`). Access points enforce a POSIX identity per application.
- It cannot be mounted from E2B, Daytona or a laptop's Docker without a network link into the VPC. It fits only if
  ooz ever runs its machines on AWS.

### Plain S3 mounts: Mountpoint, rclone, s3fs, goofys, gcsfuse

- Mountpoint (AWS, Apache-2.0) cannot rename files or edit them in place on general-purpose buckets. That breaks git,
  editors and SQLite. rclone with its VFS cache handles most programs, but there are no locks between machines.
- History comes only from bucket versioning, which AWS S3 and GCS support and R2 does not (`PutBucketVersioning` is
  unsupported). Write rules come from IAM prefix policies on each agent's key.
- E2B documents s3fs and gcsfuse in templates. These mounts are fine for read-mostly data and weak for a disk that a
  swarm writes into.

### The sandbox vendors' own volumes

- **Blaxel Agent Drive:** private preview, in the `us-was-1` region only, free during the preview. It is a FUSE client
  that mounts into running Blaxel sandboxes with read-write access from many at once. Permissions match labels on the
  sandbox and can limit it to a path: read or read-write, at most 3 rules per drive, enforced by the server for both
  the mount and the HTTP API. These are the write rules we want, but no history is described and only Blaxel machines
  can mount it.
- **Vercel Drives:** generally available. Up to 4 drives per sandbox, one read-write mount at a time, many read-only
  mounts through drive snapshots. Vercel only.
- **Daytona Volumes:** FUSE on S3, free, up to 100 per organization. A `subpath` per sandbox isolates tenants. No
  history. Daytona only.
- **Modal Volumes:** changes must be committed and reloaded explicitly. Version 2 allows writes from hundreds of
  containers; on the same file the last write wins. No history. Modal only.
- **E2B Volumes:** private beta. Mounts are fixed when the sandbox is created and cannot be added or replaced on
  resume, connect or **fork**. There are no snapshots and no read-only mounts, locking can hang, and permission bits
  are not enforced. Not usable for forked swarms in this state.

None of these cross backends, so none can be the one disk of a swarm that spans E2B and Docker.

### Baseline: a git or jj remote on the daemon

- The daemon (or a Forgejo next to it) serves one repository. It is reachable from every machine, the way the proxy
  already is. Each machine clones it into its own disk, commits, and pushes. A pre-receive hook rejects pushes that
  touch paths outside the label's prefix, and protects the main branch from history rewrites.
- It gives full history and checkout, conflicts that are explicit rather than silent, and an ID (the commit) that a
  node can record. It works on every backend, Docker included, needs no privileges, and costs nothing. Anthropic's C
  compiler run used exactly this, with lock files in `current_tasks/`.
- What it lacks: no live view (agents must pull to see others' work, and must remember to push), and git is poor for
  big binary files. jj avoids "forgot to commit", because the working copy is always a change.

## What this means for ooz

**Mounting on each backend.** The facts below come from vendor docs; none were tested by us.

| Backend | FUSE inside the machine | What we would change |
|---|---|---|
| E2B | yes: root, `/dev/fuse` (root-only by default) | template with the client; mount as root with `allow_other` |
| Docker (`ooz-world-docker`) | no: no `/dev/fuse`, no `SYS_ADMIN`, AppArmor blocks `mount` | opt-in `devices=/dev/fuse`, `cap_add=SYS_ADMIN`, `security_opt=apparmor:unconfined`; or a host mount bound in with `rslave` (Linux hosts only; then every container shares one client and one token) |
| Podman | same as Docker | same flags (rootless Podman with `/dev/fuse`: not checked) |
| Daytona | yes (Archil and Mesa guides; Daytona's own volumes are FUSE) | template |
| Modal | containers usually no, VM sandboxes yes (Archil's note) | check per sandbox type |
| Blaxel, Freestyle, Vercel | Mesa has guides for each | check |

`docker commit` does not capture what sits under a mount, so a Docker snapshot never contains the shared disk. That
is the behaviour we want.

**Forks, sleep and wake.** A memory snapshot (E2B pause, live fork, the M2 sleep) freezes the mount program together
with its open connections, cache, unsent writes, locks (Archil checkouts) and token. A fork then has N copies of one
client. The rule that works on every candidate: the daemon runs `unmount` (which flushes) before freeze, fork or
sleep, and `mount` with a fresh token after restore or wake. Mesa's 4-hour token limit makes this necessary in any
case. E2B Volumes cannot follow this rule, because mounts cannot be added on a fork.

**Recording the shared version in a node.** Every serious candidate has an ID to store:

| Candidate | ID |
|---|---|
| Mesa | change ID (plus the session bookmark) |
| Archil | checkpoint name and branch |
| Tensorlake | snapshot ID |
| lakeFS | commit ID |
| git baseline | commit ID |

Restoring a node then means mounting that version read-only, or branching from it.

**When a version is made** (a backlog question). Tensorlake and S3 Files version on every settled write, by
themselves. Mesa amends the mounted change on every write and keeps whatever you turn into a change. Archil, lakeFS
and git version only when we ask. In those three, "at every session stop" maps to one call from the daemon.

**Write rules** (a backlog question). How each candidate would express "a branch writes under its own path and reads
everything":

| Candidate | How |
|---|---|
| Mesa | one repository per prefix, mounted read-write for the owner and read-only for the rest |
| Blaxel | a label rule with a path (only 3 rules per drive) |
| JuiceFS Enterprise | a subdirectory token |
| S3-style storage | an IAM prefix policy per key |
| git | a hook that checks paths per label (most flexible) |
| Archil | cooperative only: the owner checks the path out |
| Tensorlake | per mount (read-only or read-write) |

## Recommendation

1. **Mesa first.** It is the only product that combines a real POSIX mount with jj-style history, a branch per
   session, conflict markers instead of silent loss, and read-only or read-write tokens per repository. It documents
   E2B, Daytona and Modal, and its free tier (50 GB, 1,000 repositories) covers a spike. Risks: private beta, closed
   source, a small company, rules per repository instead of per path, and 4-hour tokens. If the spike passes, the open
   design question is how to map labels to repositories.
2. **Archil second.** It is the most proven shared mount, with fast whole-disk checkpoints and branches and published
   latency numbers. Choose it if Mesa is too slow, unavailable, or too opinionated about history. The costs: we build
   "checkpoint at session stop" ourselves, write rules are cooperative, and the spike needs the $10/month Developer
   plan.
3. **Keep the git baseline as the yardstick.** If neither product clearly beats it on visibility or simplicity for
   agents, ship the baseline first. It needs no vendor, works on Docker today, and already gives history, checkout and
   write rules.
4. **Not now:**
   - JuiceFS and ZeroFS: we would build history and rules ourselves.
   - lakeFS: mount and rules are paid.
   - S3 Files: AWS only.
   - Plain S3 mounts: no locks, no history on R2.
   - The vendors' own volumes: tied to one backend.
   - Tigris: per-bucket rather than per-file history, though it is worth remembering for cheap per-branch copies of
     large data.
   - Tensorlake: the reserve.

## First spike (proposal)

Goal: answer "does it work in our machines, and how does it feel to an agent", with numbers. The spike is done by hand
or with a script in the scratchpad; ooz itself does not change.

**Needs Michał's OK before starting:** a Mesa account (free tier; may involve a waitlist), an Archil Developer plan
($10 monthly minimum), and E2B sandboxes (cents). Docker runs locally.

**Setup**
- An E2B template with `fuse3`, `user_allow_other` enabled, the `mesa` CLI and the `archil` CLI.
- A Docker image with the same contents, run by hand with
  `--device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor:unconfined`. On a Linux host, also try mounting on
  the host and binding into the container with `:rslave`.
- Mesa: repositories `shared` and `agent-a`; a token per agent. Agent A gets `agent-a:rw` and `shared:ro`; agent B gets
  `shared:rw` and `agent-a:ro`.
- Archil: one disk in conditional mode; each agent checks out its own directory.
- Baseline: a bare git repository behind the daemon's tunnel, with a pre-receive hook on paths.

**Tests** (pass and fail limits are proposals; record the real numbers either way)

| # | Test | Pass if |
|---|---|---|
| T1 | Mount in E2B and in Docker, as the agent user | mount < 5 s; `ls`, write and read work for the non-root user |
| T2 | Visibility: A writes a file, B polls until it sees the new contents (20 runs) | p95 < 5 s (Mesa: same change; Archil: after `archil sync` on A and `invalidate-cache` on B) |
| T3 | Disjoint writers: A and B each write 1,000 small files in their own directories at once | nothing lost; time recorded |
| T4 | Race: A and B append to and overwrite the same file at once | no silent loss: both sides kept (Mesa) or the loss is understood and written down (Archil, last write wins) |
| T5 | Write rules: A writes where only B may | the write fails with an error the agent can read (`EROFS` or `EACCES`); the allowed write succeeds |
| T6 | History and checkout: make 3 versions of one file (one per "session stop"), list them, read the oldest, mount the oldest read-only in a fresh sandbox | all 3 listed; the oldest readable; the ID to store in a node written down |
| T7 | E2B fork and pause with a live mount: (a) unmount before, mount after; (b) without unmounting | (a) both copies read and write, no writes lost; (b) record what breaks |
| T8 | Kill a sandbox without unmounting | record the window of lost writes and any stuck lock (Archil checkout) |
| T9 | Workloads: untar a 10,000-file tree, run `git status` and `git commit` in a repository on the mount, open SQLite | each finishes; time within 10× local disk; record anything that fails |
| T10 | Agent behaviour: one Hermes session told "write your result under your path, read the others'" | the agent completes the task and understands the errors from T5 and T4 without help |

**Also record:** the network round trip from an E2B sandbox to each vendor endpoint (with `curl -w %{time_connect}`).
The vendor's region matters more than any number above.

**Estimated effort:** half a day to a day, under $11 in total. The output would be a short results section appended
to this file, plus an entry in [SUPPORT.md](../SUPPORT.md) if a backend is involved.

## Watch list (not candidates now)

- **Space** (a16z speedrun, $2.4M pre-seed, August 2026): "AI-native distributed filesystem" for people and agents;
  private beta, about 100 users. Announced only.
- **Tilde.run**: a versioned filesystem for agent runs built on lakeFS; free private preview according to a third-party
  review. Gated preview.
- **agent-fs** (desplega-ai, open source): SQLite-backed versioning with S3 sync; v0.10.0 on 2026-06-26. Small
  project, not read in depth.
- **Box virtual filesystem** (announced 2026-03): agent writes go through Box permissions and create versions.
  Enterprise content, not sandboxes.
- **Terminal Use** (YC W26): a deployment platform for agents with persistent, shareable filesystems; mounting several
  filesystems at once was still in development at its launch.
- **Superserve**: a third-party page claims a versioned filesystem with snapshot and rollback; not confirmed in its
  docs. Mesa has a Superserve guide.
- **Research:** "Don't Let AI Agents YOLO Your Files" (arXiv 2604.13536) on control in agent filesystems, and DeltaBox
  (arXiv 2605.22781) on stateful agent sandboxes. Papers, not read in depth.
- **FlashDrive**: the search tool suggested a YC company by this name, but no source confirmed it. The only match found
  was an unrelated open-source project.

## Sources

All read on 2026-11-26. "(search)" marks facts taken from a search result summary without opening the page.

ooz:
- [docs/BACKLOG.md](../BACKLOG.md), "Shared filesystem for a swarm, with the history of every file"
- `plugins/ooz-world-docker/ooz-world-docker.py` (`run_machine`: no devices, no extra capabilities)

Mesa:
- Launch post, 2026-04-28: https://www.mesa.dev/blog/introducing-mesa-filesystem-for-agents
- Pricing: https://mesa.dev/pricing
- Docs index: https://docs.mesa.dev/llms.txt
- Versioning: https://docs.mesa.dev/content/concepts/versioning.md
- Filesystem: https://docs.mesa.dev/content/concepts/filesystem.md
- POSIX mount: https://docs.mesa.dev/content/mesafs/posix-mount.md
- Realtime and conflicts: https://docs.mesa.dev/content/mesafs/advanced/realtime.md
- Authentication and tokens: https://docs.mesa.dev/content/concepts/authentication.md
- E2B guide: https://docs.mesa.dev/content/integrations/sandboxes/e2b.md
- Usage patterns: https://docs.mesa.dev/content/usage-patterns/overview.md
- Limits: https://docs.mesa.dev/content/reference/limits.md
- YC S24: https://mastra.ai/podcasts/git-wasnt-built-for-agents-so-mesa-rebuilt-the-file-system-agents-hour
- GitHub organization: https://github.com/mesa-dot-dev

Archil:
- Docs index: https://docs.archil.com/llms.txt
- Sharing disks: https://docs.archil.com/concepts/sharing-disks.md
- Branches and checkpoints: https://docs.archil.com/concepts/branches-and-checkpoints.md
- Authorization: https://docs.archil.com/concepts/authorization.md
- Billing: https://docs.archil.com/administration/billing.md
- Pricing page (external mounts): https://archil.com/pricing
- Mounting in containers: https://docs.archil.com/mounting/containers.md
- Docker Compose: https://docs.archil.com/mounting/docker-compose.md
- Performance: https://docs.archil.com/details/performance.md
- Regions: https://docs.archil.com/reference/regions.md
- E2B's Archil page: https://e2b.dev/docs/storage/archil
- YC page (Fall 2024): https://www.ycombinator.com/companies/archil

E2B:
- Docs index: https://docs.e2b.dev/llms.txt
- Volumes: https://docs.e2b.dev/volumes.md
- Volumes beta limitations: https://docs.e2b.dev/faq/volumes-beta-limitations.md
- Cloud buckets (s3fs, gcsfuse): https://docs.e2b.dev/storage/cloud-buckets.md

Tensorlake:
- Cloud Volumes: https://docs.tensorlake.ai/filesystems/introduction.md
- Mounts: https://docs.tensorlake.ai/filesystems/filesystem-mounts.md
- Architecture: https://docs.tensorlake.ai/filesystems/architecture.md
- Core concepts: https://docs.tensorlake.ai/filesystems/core-concepts.md
- Mounting in sandboxes: https://docs.tensorlake.ai/sandboxes/mount-filesystems.md
- Billing: https://docs.tensorlake.ai/platform/billing.md

Cloudflare:
- Artifacts announcement: https://blog.cloudflare.com/artifacts-git-for-agents-beta/
- How Artifacts works: https://developers.cloudflare.com/artifacts/concepts/how-artifacts-works/
- Pricing: https://developers.cloudflare.com/artifacts/platform/pricing/
- Limits: https://developers.cloudflare.com/artifacts/platform/limits/
- ArtifactFS README: https://github.com/cloudflare/artifact-fs
- R2 S3 API compatibility (no versioning): https://developers.cloudflare.com/r2/api/s3/api/

lakeFS:
- lakeFS with E2B, 2026-07-08: https://lakefs.io/blog/ai-agent-a-versioned-filesystem-with-e2b-and-lakefs/
- Mount docs: https://docs.lakefs.io/reference/mount/ (search)
- RBAC: https://docs.lakefs.io/security/rbac/ (search)
- Summer 2026 release: https://lakefs.io/blog/lakefs-summer-2026-release-ai-governance/ (search)

Tigris:
- Snapshots and forks: https://www.tigrisdata.com/docs/buckets/snapshots-and-forks/
- Forks for agents: https://www.tigrisdata.com/docs/ai-agents/bucket-forks-and-snapshots.md
- "Fifty agents, one bucket": https://www.tigrisdata.com/blog/fifty-agents-one-bucket/
- Pricing: https://www.tigrisdata.com/pricing/
- TigrisFS: https://github.com/tigrisdata/tigrisfs

JuiceFS:
- Clone: https://github.com/juicedata/juicefs/blob/main/docs/en/guide/clone.md
- Trash: https://github.com/juicedata/juicefs/blob/main/docs/en/security/trash.md
- Enterprise command reference: https://juicefs.com/docs/cloud/reference/command_reference
- JuiceFS vs ZeroFS: https://juicefs.com/docs/community/comparison/juicefs_vs_zerofs

ZeroFS:
- README: https://github.com/Barre/ZeroFS

Turso AgentFS:
- README: https://github.com/tursodatabase/agentfs
- Manual: https://github.com/tursodatabase/agentfs/blob/main/MANUAL.md
- Docs: https://docs.turso.tech/agentfs/introduction

Amazon:
- S3 Files: https://docs.aws.amazon.com/AmazonS3/latest/userguide/s3-files.html
- S3 Files synchronization: https://docs.aws.amazon.com/AmazonS3/latest/userguide/s3-files-synchronization.html
- Mountpoint semantics: https://github.com/awslabs/mountpoint-s3/blob/main/doc/SEMANTICS.md

Sandbox vendors:
- Blaxel Agent Drive: https://docs.blaxel.ai/Agent-drive/Overview.md
- Blaxel drive permissions: https://docs.blaxel.ai/Agent-drive/Permissions.md
- Vercel Drives: https://vercel.com/docs/sandbox/concepts/drives
- Daytona Volumes: https://www.daytona.io/docs/en/volumes
- Modal Volumes: https://modal.com/docs/guide/volumes

Background and watch list:
- Lightspeed, "File systems for agents" (2026-10-28): https://lsvp.com/stories/file-systems-for-agents
- Space funding: https://thenextweb.com/news/space-ai-native-filesystem-a16z-speedrun-2-4m (search)
- Tilde.run review: https://dev.to/andrew-ooo/tilderun-review-versioned-filesystem-for-ai-agents-1hf3 (search)
- agent-fs: https://github.com/desplega-ai/agent-fs (search)
- Box virtual filesystem: https://www.blocksandfiles.com/ai-ml/2026/03/09/box-pitches-virtual-filesystem-layer-for-ai-agents/5208017 (search)
- Terminal Use launch: https://news.ycombinator.com/item?id=47311657 (search)
