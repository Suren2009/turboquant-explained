# TurboQuant Explained

Static GitHub Pages explainer plus an Android benchmark app for TurboQuant vector search.

Live site after Pages deploy:

https://ravisankarg.github.io/turboquant-explained/

## What Is In This Repo

- `index.html`, `styles.css`, `script.js`: the GitHub Pages explainer with visualizations, benchmark tables, and Android app documentation.
- `turbovec/`: cloned and extended Rust TurboVec/TurboQuant implementation.
- `android/TurboQuantBench/`: Android app that calls the Rust search/index code through JNI.
- `releases/android/TurboQuantBench-release.apk`: release APK tested on Samsung Galaxy S25 Ultra.
- `docs/ANDROID_APP.md`: app usage, build, and implementation notes.
- `docs/BENCHMARK_RESULTS.md`: S25 Ultra benchmark results and KPI definitions.

## Android Benchmark Flow

The app does this on-device:

1. Download either the first 50,000 or first 1,000,000 Cohere 768-d vectors from Hugging Face raw `.f32` data.
2. Downloads continue in a foreground data-sync service if the app is backgrounded or the screen turns off. Interrupted transfers resume from the saved `.part` byte offset.
3. Tap the benchmark button; it detects every downloaded dataset and runs in a foreground service, so the job continues if the app is backgrounded or the screen turns off.
4. For each available dataset, build an exact FP32 baseline for recall ground truth.
5. Build the bundled HNSW graph baseline and TurboQuant indexes at 8, 4, 3, and 2 bits.
6. Run 1000 self queries and 1000 deterministic random mixture queries per dataset.
7. Report one combined KPI table with dataset, vector count, R@1, R@10, index time, prepare time, search latency, ROM, and RAM. Raw f32 database staging is capped at 100 MB while building/searching benchmark methods.

Install the tested APK:

```bash
adb install -r releases/android/TurboQuantBench-release.apk
```

Build locally:

```bash
cd android/TurboQuantBench
cp local.properties.example local.properties
# edit sdk.dir if needed
JAVA_HOME=/home/ravi/AG/Android_SDK/jdk \
PATH=/home/ravi/AG/Android_SDK/jdk/bin:/home/ravi/AG/Android_SDK/gradle/bin:$HOME/.cargo/bin:$PATH \
gradle assembleRelease
```

If `app/release.keystore` is absent, the Gradle build falls back to debug signing for local reproducibility.

## S25 Ultra Results

Measured dataset: first 50K vectors from `YoKONCy/Cohere-1M-wikipedia-768d`, 768 dimensions. The app can now also download and benchmark the first 1M vectors when enough storage and runtime are available on the phone.

| Method | Bits | Self R@1 | Self R@10 | Random R@1 | Random R@10 | Index ms | Prep ms | Write ms | Self ms | Random ms | us/query | ROM | RAM delta |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| exact fp32 | 32 | 100.00% | 100.00% | 100.00% | 100.00% | 0.0 | 0.0 | 0.0 | 4155.7 | 4155.7 | 4155.7 | 146.5 MB | 146.5 MB |
| turbovec | 8 | 100.00% | 100.00% | 100.00% | 100.00% | 1293.7 | 259.4 | 17.2 | 4886.6 | 4890.9 | 4888.8 | 36.8 MB | 124.4 MB |
| turbovec | 4 | 100.00% | 100.00% | 99.20% | 100.00% | 994.9 | 147.4 | 8.1 | 143.6 | 149.8 | 146.7 | 18.5 MB | 78.5 MB |
| turbovec | 3 | 100.00% | 100.00% | 99.20% | 100.00% | 977.0 | 74.0 | 6.0 | 148.0 | 153.0 | 150.5 | 13.9 MB | 34.4 MB |
| turbovec | 2 | 99.60% | 100.00% | 89.70% | 99.80% | 927.1 | 79.5 | 4.3 | 83.2 | 80.4 | 81.8 | 9.4 MB | 37.6 MB |

`us/query` is the warm query latency after `prepare()` has already built search caches.

## Rust Changes

The cloned TurboVec code was extended to support 8-bit indexes:

- `turbovec/turbovec/src/lib.rs`: constructors accept `bit_width=8`.
- `turbovec/turbovec/src/io.rs`: persisted `.tv` / `.tvim` load validation accepts 8-bit.
- `turbovec/turbovec/src/encode.rs`: 8-bit quantization uses binary search over Lloyd-Max boundaries.
- `turbovec/turbovec/src/search.rs`: Android ARM path has a block-major 8-bit byte scorer with NEON-built query-centroid LUTs.

Low-bit 2/3/4 search keeps the original optimized NEON nibble-LUT path.

## Why Native Is Used

The fast paths are in Rust/JNI, not Java:

- One foreground service enters native code for the full benchmark, so the run survives backgrounding and screen-off periods.
- Rayon parallelism is used for FP32 baseline and exact truth generation.
- HNSW is bundled into the same native library via `hnsw_rs`; it does not require any separate install on the phone.
- TurboQuant search scans a blocked 32-vector layout prepared once by `prepare()`.
- 2/3/4-bit search uses ARM NEON lookup-table kernels.
- 8-bit search uses exact byte-code centroid scoring with a NEON-precomputed query LUT.

Java handles UI, download progress, and table rendering only.

---

## TurboVec Android Library API (`com.turbovec.lib`)

A high-performance Android library AAR containing the quantized vector index `TurboVecIndex` with stable external `long` IDs.

### Installation

Copy the release AAR from [releases/android/turbovec-lib-release.aar](releases/android/turbovec-lib-release.aar) into your project's `libs` folder, and add it to your `build.gradle` dependencies:

```groovy
dependencies {
    implementation files('libs/turbovec-lib-release.aar')
}
```

Ensure your app targets the `arm64-v8a` ABI in your `build.gradle`:

```groovy
android {
    defaultConfig {
        ndk {
            abiFilters "arm64-v8a"
        }
    }
}
```

### API Usage Example

```java
import com.turbovec.lib.TurboVecIndex;

// 1. Instantiate the index (if file exists, it auto-loads it; otherwise creates a fresh one)
String indexPath = context.getFilesDir() + "/vectors.tvim";
int dim = 384;      // Dimension must be positive and a multiple of 8
int bitWidth = 4;   // Quantization bits (2, 3, 4, or 8)

try (TurboVecIndex index = new TurboVecIndex(dim, bitWidth, indexPath)) {

    // 2. Insert vectors with stable external long IDs (writes are thread-safe / synchronized)
    float[] vectors = new float[] { /* 5 * 384 flat float values */ };
    long[] ids = new long[] { 101L, 102L, 103L, 104L, 105L };
    index.add(vectors, dim, ids);

    // Warm native search caches (optional, avoids cold-first-query latency)
    index.prepare();

    // 3. Search Top-K nearest neighbors (reads are lock-free / non-synchronized)
    float[] query = new float[] { /* 384-d query vector */ };
    int k = 3;
    float[] outScores = new float[k]; // pre-allocated
    long[] outIds = new long[k];      // pre-allocated
    
    int resultCount = index.search(query, k, outScores, outIds);
    for (int i = 0; i < resultCount; i++) {
        System.out.println("Rank " + (i + 1) + ": ID=" + outIds[i] + ", Score=" + outScores[i]);
    }

    // 4. Delete vectors by stable ID (writes are thread-safe / synchronized)
    boolean removed = index.remove(103L);
    int batchRemoved = index.removeAll(new long[]{ 104L, 105L });

    // 5. Persist changes to disk (writes are thread-safe / synchronized)
    index.save(); // saves to the constructor-provided path
} catch (IOException e) {
    e.printStackTrace();
}
```

### Complete Class Reference

#### Constructors & Loaders
- `public TurboVecIndex(int dim, int bitWidth, String filePath) throws IOException`  
  Constructs a new index. If the file at `filePath` exists, it automatically loads it instead of creating a fresh one.
- `public static TurboVecIndex create(int dim, int bitWidth)`  
  Creates a new empty in-memory index without a default file path.
- `public static TurboVecIndex load(String filePath) throws IOException`  
  Loads an existing index file from disk.

#### Mutation (Synchronized)
- `public synchronized void add(float[] vectors, int dim, long[] ids)`  
  Adds `n` vectors (flat array of size `n * dim`) each mapped to a unique external ID.
- `public synchronized boolean remove(long id)`  
  Removes the vector with the given stable ID. Returns `true` if found and removed.
- `public synchronized int removeAll(long[] ids)`  
  Removes multiple vectors. Returns the count of successfully removed elements.
- `public synchronized void save() throws IOException`  
  Saves the index to the file path supplied at construction.
- `public synchronized void save(String filePath) throws IOException`  
  Saves the index to a new file path.
- `public synchronized void prepare()`  
  Pre-builds the internal search structures (blocked layout, centroid codebook, rotation matrices) to avoid query latency on first search.
- `public synchronized void close()`  
  Frees native heap memory immediately (also handled by try-with-resources).

#### Search & Query (Lock-Free)
- `public int search(float[] queries, int k, float[] scores, long[] ids)`  
  Searches for the nearest neighbors. Fills `scores` and `ids` arrays (which must be pre-allocated to size `queryCount * k`) and returns the number of filled results.
- `public boolean contains(long id)`  
  Checks if the stable ID exists in the index.
- `public int size()`  
  Returns the number of vectors in the index.
- `public int dim()`  
  Returns the vector dimensionality.
- `public int bitWidth()`  
  Returns the storage bit width (2, 3, 4, or 8).
