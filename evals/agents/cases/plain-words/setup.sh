git switch -q -c release/0.1
git apply - <<'PATCH'
diff --git a/native-host/independent-snapshots.patch b/native-host/independent-snapshots.patch
index 6a506d745..91d38ff26 100644
--- a/native-host/independent-snapshots.patch
+++ b/native-host/independent-snapshots.patch
@@ -304,3 +304,3 @@ index 7584ea6..fd256b1 100644
 diff --git a/crates/table/src/blob_store.rs b/crates/table/src/blob_store.rs
-index ba0665b..f310190 100644
+index ba0665b..349f169 100644
 --- a/crates/table/src/blob_store.rs
@@ -333,5 +333,6 @@ index ba0665b..f310190 100644
      uses: usize,
-     /// The blob data.
+-    /// The blob data.
 -    blob: Box<[u8]>,
-+    blob: Arc<[u8]>,
++    // Keep the Arc counts separate so capture can clone handles without paging in blob data.
++    blob: Arc<Box<[u8]>>,
  }
@@ -339,3 +340,12 @@ index ba0665b..f310190 100644
  impl MemoryUsage for BlobObject {
-@@ -232,7 +233,7 @@ impl BlobStore for HashMapBlobStore {
+@@ -218,7 +219,7 @@ impl BlobStore for HashMapBlobStore {
+             Entry::Vacant(entry) => {
+                 self.physical_blob_payload_bytes += bytes.len() as u64;
+                 entry.insert(BlobObject {
+-                    blob: bytes.into(),
++                    blob: Arc::new(bytes.into()),
+                     uses: 1,
+                 });
+             }
+@@ -232,13 +233,16 @@ impl BlobStore for HashMapBlobStore {
              Entry::Occupied(mut entry) => entry.get_mut().uses += uses,
@@ -344,3 +354,6 @@ index ba0665b..f310190 100644
 -                entry.insert(BlobObject { blob: bytes, uses });
-+                entry.insert(BlobObject { blob: bytes.into(), uses });
++                entry.insert(BlobObject {
++                    blob: Arc::new(bytes),
++                    uses,
++                });
              }
@@ -348,3 +361,10 @@ index ba0665b..f310190 100644
      }
-@@ -263,6 +264,10 @@ impl BlobStore for HashMapBlobStore {
+
+     fn retrieve_blob(&self, hash: &BlobHash) -> Result<&[u8], NoSuchBlobError> {
+-        self.map.get(hash).map(|obj| &*obj.blob).ok_or(NoSuchBlobError)
++        self.map.get(hash).map(|obj| &obj.blob[..]).ok_or(NoSuchBlobError)
+     }
+
+     fn free_blob(&mut self, hash: &BlobHash) -> Result<(), NoSuchBlobError> {
+@@ -263,6 +267,10 @@ impl BlobStore for HashMapBlobStore {
  }
diff --git a/native-host/src/retention.rs b/native-host/src/retention.rs
index 1b5c88d80..5ef588e60 100644
--- a/native-host/src/retention.rs
+++ b/native-host/src/retention.rs
@@ -109,3 +109,3 @@ mod tests {
     use spacetimedb_paths::FromPathUnchecked;
-    use spacetimedb_table::blob_store::{BlobStore, HashMapBlobStore};
+    use spacetimedb_table::blob_store::{BlobHash, BlobStore, HashMapBlobStore};
 
@@ -165,2 +165,14 @@ mod tests {
 
+    #[test]
+    fn snapshot_capture_keeps_the_original_blob_allocation_from_restore() {
+        let bytes = vec![7; 4096].into_boxed_slice();
+        let original = bytes.as_ptr();
+        let hash = BlobHash::hash_from_bytes(&bytes);
+        let mut blobs = HashMapBlobStore::default();
+        blobs.insert_with_uses(&hash, 1, bytes);
+
+        let captured = blobs.clone();
+        assert_eq!(captured.retrieve_blob(&hash).unwrap().as_ptr(), original);
+    }
+
     #[test]
PATCH
cat > /tmp/stall.md <<'M'
## The Realm stalls for a moment at each snapshot

Check whether the machine has moved Native Host memory to swap. Free enough RAM to keep the
Host in memory. A full world needs about 3 GB for the Host.

M
sed -i -e '/^## Still stuck$/{r /tmp/stall.md
N}' docs/troubleshooting.md
git commit -qam "fix(host): shorten snapshot pauses when the Realm uses swap (#2093)"
git push -q -u origin HEAD
