;; Conformance U0 — files (capabilities `log`, `fs`): `wasi:filesystem` sobre a pasta pessoal.
;; Esperado nas duas edições (pasta pessoal vazia), logs:
;;   "preopen=/data/home", "arquivo=olamundo", "tamanho=8", "mtime=1" (ou "mtime=0" se o volume não guarda hora),
;;   "listagem=d", "renomeou=e", "sem-arquivo", "fora=proibido"
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "wasi:filesystem/preopens@0.2.12" "get-directories" (func $dirs (param i32)))
  (import "wasi:filesystem/types@0.2.12" "[method]descriptor.open-at"
    (func $open (param i32 i32 i32 i32 i32 i32 i32)))
  (import "wasi:filesystem/types@0.2.12" "[method]descriptor.write"
    (func $write (param i32 i32 i32 i64 i32)))
  (import "wasi:filesystem/types@0.2.12" "[method]descriptor.write-via-stream"
    (func $wstream (param i32 i64 i32)))
  (import "wasi:filesystem/types@0.2.12" "[method]descriptor.read-via-stream"
    (func $rstream (param i32 i64 i32)))
  (import "wasi:filesystem/types@0.2.12" "[method]descriptor.stat" (func $stat (param i32 i32)))
  (import "wasi:filesystem/types@0.2.12" "[method]descriptor.create-directory-at"
    (func $mkdir (param i32 i32 i32 i32)))
  (import "wasi:filesystem/types@0.2.12" "[method]descriptor.read-directory" (func $readdir (param i32 i32)))
  (import "wasi:filesystem/types@0.2.12" "[method]directory-entry-stream.read-directory-entry"
    (func $nextent (param i32 i32)))
  (import "wasi:filesystem/types@0.2.12" "[method]descriptor.rename-at"
    (func $rename (param i32 i32 i32 i32 i32 i32 i32)))
  (import "wasi:filesystem/types@0.2.12" "[method]descriptor.unlink-file-at"
    (func $unlink (param i32 i32 i32 i32)))
  (import "wasi:filesystem/types@0.2.12" "[method]descriptor.remove-directory-at"
    (func $rmdir (param i32 i32 i32 i32)))
  (import "wasi:io/streams@0.2.12" "[method]output-stream.blocking-write-and-flush"
    (func $swrite (param i32 i32 i32 i32)))
  (import "wasi:io/streams@0.2.12" "[method]input-stream.blocking-read"
    (func $sread (param i32 i64 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 16384))

  (data (i32.const 16) "n.txt")                ;; 5
  (data (i32.const 32) "ola")                  ;; 3
  (data (i32.const 48) "mundo")                ;; 5
  (data (i32.const 64) "d")                    ;; 1
  (data (i32.const 80) "../x")                 ;; 4
  (data (i32.const 96) "/data/home")           ;; 10 (esperado)
  (data (i32.const 112) "preopen=/data/home")  ;; 18
  (data (i32.const 144) "arquivo=")             ;; 8 (+ bytes lidos)
  (data (i32.const 176) "tamanho=8")            ;; 9
  (data (i32.const 192) "listagem=d")           ;; 10
  (data (i32.const 208) "sem-arquivo")          ;; 11
  (data (i32.const 224) "fora=proibido")        ;; 13
  (data (i32.const 240) "erro")                 ;; 4
  (data (i32.const 1000) "e")                    ;; 1
  (data (i32.const 1024) "mtime=1")              ;; 7
  (data (i32.const 1040) "mtime=0")              ;; 7
  (data (i32.const 1056) "renomeou=e")           ;; 10

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $fail (param $where i32) (result i32)
    (call $log (i32.const 4) (i32.const 240) (i32.const 4))
    (i32.store (i32.const 700) (local.get $where))
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 240))
    (i32.store (i32.const 520) (i32.const 4))
    (i32.const 512))

  (func (export "run") (result i32)
    (local $root i32) (local $fd i32) (local $ws i32) (local $rs i32) (local $ds i32) (local $n i32)
    ;; get-directories → [(root, "/data/home")]
    (call $dirs (i32.const 256))
    (if (i32.ne (i32.load (i32.const 260)) (i32.const 1)) (then (return (call $fail (i32.const 1)))))
    (local.set $root (i32.load (i32.load (i32.const 256))))
    (if (i32.ne (i32.load offset=8 (i32.load (i32.const 256))) (i32.const 10)) (then (return (call $fail (i32.const 2)))))
    (call $log (i32.const 2) (i32.const 112) (i32.const 18))

    ;; open-at(root, 0, "n.txt", create=1, read|write=3)
    (call $open (local.get $root) (i32.const 0) (i32.const 16) (i32.const 5) (i32.const 1) (i32.const 3) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 3)))))
    (local.set $fd (i32.load (i32.const 260)))
    ;; write(fd, "ola", offset 0) → ok(3)
    (call $write (local.get $fd) (i32.const 32) (i32.const 3) (i64.const 0) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 4)))))
    ;; write-via-stream(fd, 3) + blocking-write-and-flush("mundo")
    (call $wstream (local.get $fd) (i64.const 3) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 5)))))
    (local.set $ws (i32.load (i32.const 260)))
    (call $swrite (local.get $ws) (i32.const 48) (i32.const 5) (i32.const 300))
    (if (i32.load8_u (i32.const 300)) (then (return (call $fail (i32.const 6)))))
    ;; read-via-stream(fd, 0) + blocking-read(100) → "olamundo"
    (call $rstream (local.get $fd) (i64.const 0) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 7)))))
    (local.set $rs (i32.load (i32.const 260)))
    (call $sread (local.get $rs) (i64.const 100) (i32.const 300))
    (if (i32.load8_u (i32.const 300)) (then (return (call $fail (i32.const 8)))))
    (local.set $n (i32.load (i32.const 308)))
    (memory.copy (i32.const 152) (i32.load (i32.const 304)) (local.get $n))
    (call $log (i32.const 2) (i32.const 144) (i32.add (i32.const 8) (local.get $n)))
    ;; stat → tamanho (u64 em ret+24)
    (call $stat (local.get $fd) (i32.const 400))
    (if (i32.load8_u (i32.const 400)) (then (return (call $fail (i32.const 9)))))
    (if (i64.eq (i64.load (i32.const 424)) (i64.const 8))
      (then (call $log (i32.const 2) (i32.const 176) (i32.const 9))))
    ;; data-modification-timestamp: option<datetime> em ret+56 (tag)
    (if (i32.load8_u (i32.const 456))
      (then (call $log (i32.const 2) (i32.const 1024) (i32.const 7)))
      (else (call $log (i32.const 2) (i32.const 1040) (i32.const 7))))

    ;; create-directory-at("d"); read-directory(root) → contém "d"
    (call $mkdir (local.get $root) (i32.const 64) (i32.const 1) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 10)))))
    (call $readdir (local.get $root) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 11)))))
    (local.set $ds (i32.load (i32.const 260)))
    ;; procura "d" entre as entradas (a pasta pessoal pode ter outras)
    (local.set $n (i32.const 0))
    (block $done
      (loop $next
        (call $nextent (local.get $ds) (i32.const 300))
        (br_if $done (i32.load8_u (i32.const 300)))               ;; erro
        (br_if $done (i32.eqz (i32.load8_u (i32.const 304))))     ;; fim da listagem
        (if (i32.and
              (i32.eq (i32.load (i32.const 316)) (i32.const 1))
              (i32.eq (i32.load8_u (i32.load (i32.const 312))) (i32.const 100)))   ;; "d"
          (then (local.set $n (i32.const 1)) (br $done)))
        (br $next)))
    (if (i32.eqz (local.get $n)) (then (return (call $fail (i32.const 12)))))
    (call $log (i32.const 2) (i32.const 192) (i32.const 10))
    ;; rename-at("d" → "e"): pasta
    (call $rename (local.get $root) (i32.const 64) (i32.const 1) (local.get $root) (i32.const 1000) (i32.const 1) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 15)))))
    (call $log (i32.const 2) (i32.const 1056) (i32.const 10))

    ;; remove tudo; reabrir n.txt → no-entry (20)
    (call $unlink (local.get $root) (i32.const 16) (i32.const 5) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 13)))))
    (call $rmdir (local.get $root) (i32.const 1000) (i32.const 1) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 14)))))
    (call $open (local.get $root) (i32.const 0) (i32.const 16) (i32.const 5) (i32.const 0) (i32.const 1) (i32.const 256))
    (if (i32.and (i32.load8_u (i32.const 256)) (i32.eq (i32.load8_u (i32.const 260)) (i32.const 20)))
      (then (call $log (i32.const 2) (i32.const 208) (i32.const 11))))

    ;; "../x" → not-permitted (31)
    (call $open (local.get $root) (i32.const 0) (i32.const 80) (i32.const 4) (i32.const 0) (i32.const 1) (i32.const 256))
    (if (i32.and (i32.load8_u (i32.const 256)) (i32.eq (i32.load8_u (i32.const 260)) (i32.const 31)))
      (then (call $log (i32.const 2) (i32.const 224) (i32.const 13))))

    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
