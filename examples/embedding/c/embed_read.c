/**
 * @file embed_read.c
 * @brief Minimal C consumer of libtfs-rs's embedding ABI
 *        (<tebako/fs/embed.h>).
 *
 * usage: embed_read <image-path>
 *
 * Opens one `.tfs`/archive image three ways — from a local file, from
 * memory, and through a lazy range-fetch callback over the same file —
 * lists the root directory, stats and prints `hello.txt`, and proves a
 * missing path answers the named failure. Exit 0 when every check holds.
 *
 * Build (from the repository root, after `cargo build -p tfs`):
 *
 *     cc -I include examples/embedding/c/embed_read.c \
 *        -L target/debug -ltfs -Wl,-rpath,target/debug \
 *        -o embed_read
 *     ./embed_read path/to/image.tfs
 *
 * Plain C: no C++, no Rust headers, only the exported tebako_img_*
 * symbols and the header.
 */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <tebako/fs/embed.h>

/* From <tebako/fs/c_api.h> (the errno channel the embedding ABI also sets). */
extern int tebako_get_errno(void);
extern const char *tebako_strerror(int err);

static const char *const EXPECTED = "hello from the embedding ABI\n";

/* ---- a range-fetch source over a local file (the lazy open) ---- */

typedef struct {
  FILE *file;
  unsigned long long size;
} file_source;

static long long fetch_from_file(void *userdata,
                                 unsigned long long offset,
                                 unsigned long long len,
                                 unsigned char *buf)
{
  file_source *src = (file_source *)userdata;
  if (offset >= src->size) {
    return 0; /* end of image: a short (empty) answer */
  }
  if (len > src->size - offset) {
    len = src->size - offset;
  }
  /* The example images are small (long offsets); a production source
   * would use a 64-bit seek (fseeko / _fseeki64). */
  if (fseek(src->file, (long)offset, SEEK_SET) != 0) {
    return -1;
  }
  return (long long)fread(buf, 1, (size_t)len, src->file);
}

/* ---- directory visitor ---- */

static void print_entry(void *userdata, const char *name, int is_dir)
{
  int *count = (int *)userdata;
  printf("  %s%s\n", name, is_dir ? "/" : "");
  (*count)++;
}

/* Read a whole file into a malloc'd buffer; returns NULL on failure. */
static unsigned char *read_file(const char *path, size_t *size_out)
{
  FILE *f = fopen(path, "rb");
  unsigned char *buf;
  long size;
  if (f == NULL) {
    return NULL;
  }
  if (fseek(f, 0, SEEK_END) != 0) {
    fclose(f);
    return NULL;
  }
  size = ftell(f);
  if (size <= 0 || fseek(f, 0, SEEK_SET) != 0) {
    fclose(f);
    return NULL;
  }
  buf = (unsigned char *)malloc((size_t)size);
  if (buf == NULL) {
    fclose(f);
    return NULL;
  }
  if (fread(buf, 1, (size_t)size, f) != (size_t)size) {
    free(buf);
    fclose(f);
    return NULL;
  }
  fclose(f);
  *size_out = (size_t)size;
  return buf;
}

/* Stat + pread hello.txt through an open handle; 0 when it matches. */
static int check_hello(tebako_img *img, const char *label)
{
  struct tebako_img_stat st;
  char buf[64];
  long long n;

  memset(&st, 0, sizeof(st));
  if (tebako_img_stat(img, "hello.txt", &st) != 0) {
    fprintf(stderr, "[%s] stat failed: %s\n", label, tebako_img_last_error());
    return 1;
  }
  if (st.kind != TEBAKO_IMG_KIND_FILE) {
    fprintf(stderr, "[%s] hello.txt is not a regular file (kind %u)\n", label, st.kind);
    return 1;
  }
  memset(buf, 0, sizeof(buf));
  n = tebako_img_pread(img, "hello.txt", buf, sizeof(buf), 0);
  if (n < 0) {
    fprintf(stderr, "[%s] pread failed: %s\n", label, tebako_img_last_error());
    return 1;
  }
  if ((unsigned long long)n != st.size) {
    fprintf(stderr, "[%s] pread answered %lld of %llu bytes\n", label, n,
            (unsigned long long)st.size);
    return 1;
  }
  if ((size_t)n != strlen(EXPECTED) || memcmp(buf, EXPECTED, (size_t)n) != 0) {
    fprintf(stderr, "[%s] unexpected content: %.*s\n", label, (int)n, buf);
    return 1;
  }
  printf("[%s] hello.txt kind=file size=%llu content=%.*s", label,
         (unsigned long long)st.size, (int)n, buf);
  return 0;
}

int main(int argc, char **argv)
{
  tebako_img *img = NULL;
  int entries = 0;
  int failed = 0;
  unsigned char *bytes = NULL;
  size_t size = 0;
  FILE *file = NULL;
  file_source source;

  if (argc != 2) {
    fprintf(stderr, "usage: %s <image-path>\n", argv[0]);
    return 2;
  }
  printf("embedding ABI version %d\n", tebako_img_abi_version());

  /* 1. From a local file. */
  if (tebako_img_open_file(argv[1], &img) != 0) {
    fprintf(stderr, "open_file failed: %s\n", tebako_img_last_error());
    return 1;
  }
  printf("[file] root entries:\n");
  if (tebako_img_readdir(img, "/", print_entry, &entries) != 0 || entries == 0) {
    fprintf(stderr, "[file] readdir failed: %s\n", tebako_img_last_error());
    failed = 1;
  }
  failed |= check_hello(img, "file");

  /* A missing path is the named failure, never a fake zero. */
  {
    struct tebako_img_stat st;
    if (tebako_img_stat(img, "no-such-file.txt", &st) != -1 ||
        tebako_get_errno() == 0) {
      fprintf(stderr, "[file] a missing path must fail\n");
      failed = 1;
    } else {
      printf("[file] missing path -> errno=%d (%s) %s\n", tebako_get_errno(),
             tebako_strerror(tebako_get_errno()), tebako_img_last_error());
    }
  }
  if (tebako_img_close(img) != 0) {
    fprintf(stderr, "close failed: %s\n", tebako_img_last_error());
    failed = 1;
  }

  /* 2. From memory (the bytes are copied; the buffer may go afterwards). */
  bytes = read_file(argv[1], &size);
  if (bytes == NULL) {
    fprintf(stderr, "cannot read %s\n", argv[1]);
    return 1;
  }
  img = NULL;
  if (tebako_img_open_memory(bytes, size, &img) != 0) {
    fprintf(stderr, "open_memory failed: %s\n", tebako_img_last_error());
    free(bytes);
    return 1;
  }
  failed |= check_hello(img, "memory");
  tebako_img_close(img);
  free(bytes);

  /* 3. Lazily, through the range-fetch callback (LimniFS images only). */
  file = fopen(argv[1], "rb");
  if (file == NULL || fseek(file, 0, SEEK_END) != 0) {
    fprintf(stderr, "cannot open %s for the lazy leg\n", argv[1]);
    if (file != NULL) {
      fclose(file);
    }
    return 1;
  }
  source.file = file;
  source.size = (unsigned long long)ftell(file);
  img = NULL;
  if (tebako_img_open_lazy(fetch_from_file, &source, source.size, &img) != 0) {
    /* A non-LimniFS image is the named ENOTSUP: not a failure of this
     * example, an honest capability answer (spec 39 §2). */
    printf("[lazy] not available for this image: %s\n", tebako_img_last_error());
  } else {
    failed |= check_hello(img, "lazy");
    tebako_img_close(img);
  }
  fclose(file);

  if (failed != 0) {
    fprintf(stderr, "FAILED\n");
    return 1;
  }
  printf("ok\n");
  return 0;
}
