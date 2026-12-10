//! Programas de teste de ring 3, em código de máquina x86-64 escrito à mão.
//!
//! Servem para os gates da C5d-1, antes de existir carregador ELF (C5d-2).
//! Todos são carregados em `USER_CODE`.

use alloc::vec::Vec;

/// `log("Olá do Ring 3!")` e `exit(42)`.
pub fn hello() -> Vec<u8> {
    const MSG: &[u8] = "Olá do Ring 3!".as_bytes();
    let mut code = Vec::new();
    code.extend_from_slice(&[0x48, 0x8D, 0x3D, 0x17, 0x00, 0x00, 0x00]); // lea rdi, [rip+0x17] → MSG
    code.push(0xBE); // mov esi, len
    code.extend_from_slice(&(MSG.len() as u32).to_le_bytes());
    code.extend_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00]); // mov eax, SYS_LOG
    code.extend_from_slice(&[0xCD, 0x80]); // int 0x80
    code.extend_from_slice(&[0xBF, 0x2A, 0x00, 0x00, 0x00]); // mov edi, 42
    code.extend_from_slice(&[0x31, 0xC0]); // xor eax, eax  (SYS_EXIT)
    code.extend_from_slice(&[0xCD, 0x80]); // int 0x80
    code.extend_from_slice(&[0x0F, 0x0B]); // ud2 (não deve chegar aqui)
    debug_assert_eq!(code.len(), 30, "o deslocamento do lea assume MSG em 30");
    code.extend_from_slice(MSG);
    code
}

/// Lê um endereço do kernel → #PF em ring 3.
pub fn fault_memory() -> Vec<u8> {
    let mut code = vec![0x48, 0xA1]; // movabs rax, [imm64]
    code.extend_from_slice(&0xFFFF_8000_0000_0000u64.to_le_bytes());
    code.extend_from_slice(&[0x0F, 0x0B]); // ud2
    code
}

/// Instrução privilegiada (`cli`) → #GP em ring 3.
pub fn fault_privileged() -> Vec<u8> {
    vec![0xFA, 0x0F, 0x0B] // cli; ud2
}

/// Chama `input_poll` (sem a capability `input`) e sai com o retorno: o
/// kernel deve recusar (código -1) mesmo sem runtime no meio.
pub fn input_poll_denied() -> Vec<u8> {
    vec![
        0xB8, 0x0C, 0x00, 0x00, 0x00, // mov eax, 12 (input_poll)
        0x31, 0xFF, //                   xor edi, edi
        0xCD, 0x80, //                   int 0x80
        0x48, 0x89, 0xC7, //             mov rdi, rax
        0x31, 0xC0, //                   xor eax, eax (exit)
        0xCD, 0x80, //                   int 0x80
        0xEB, 0xFE, //                   jmp $
    ]
}

/// Põe um `ret` na pilha e chama a pilha (W^X, C10d): com NX na pilha, #PF
/// na busca da instrução; sem NX, voltaria e sairia com código 0.
pub fn exec_stack() -> Vec<u8> {
    vec![
        0x6A, 0xC3, //       push -61 (o byte em [rsp] é 0xC3 = ret)
        0xFF, 0xD4, //       call rsp
        0x31, 0xFF, //       xor edi, edi
        0x31, 0xC0, //       xor eax, eax (exit 0)
        0xCD, 0x80, //       int 0x80
        0x0F, 0x0B, //       ud2
    ]
}

/// Laço infinito sem syscalls: só sai por preempção.
pub fn spin() -> Vec<u8> {
    vec![0xEB, 0xFE] // jmp $
}

use alloc::vec;

/// Montador mínimo para os programas de handles: cada `expect*` compara `rax` com o esperado e,
/// se diferir, sai com o número do passo (0 = tudo certo).
struct Asm {
    c: Vec<u8>,
    step: u32,
}

impl Asm {
    fn new() -> Self {
        Asm {
            c: vec![0x48, 0x81, 0xEC, 0x80, 0x00, 0x00, 0x00], // sub rsp, 128
            step: 0,
        }
    }
    fn imm64(&mut self, op: [u8; 2], v: u64) {
        self.c.extend_from_slice(&op);
        self.c.extend_from_slice(&v.to_le_bytes());
    }
    fn rdi(&mut self, v: u64) {
        self.imm64([0x48, 0xBF], v);
    }
    fn rsi(&mut self, v: u64) {
        self.imm64([0x48, 0xBE], v);
    }
    fn rdx(&mut self, v: u64) {
        self.imm64([0x48, 0xBA], v);
    }
    fn r10(&mut self, v: u64) {
        self.imm64([0x49, 0xBA], v);
    }
    /// `mov rdi, rbx` / `mov rdi, r12`.
    fn rdi_rbx(&mut self) {
        self.c.extend_from_slice(&[0x48, 0x89, 0xDF]);
    }
    fn rdi_r12(&mut self) {
        self.c.extend_from_slice(&[0x4C, 0x89, 0xE7]);
    }
    fn save_rbx(&mut self) {
        self.c.extend_from_slice(&[0x48, 0x89, 0xC3]);
    }
    fn save_r12(&mut self) {
        self.c.extend_from_slice(&[0x49, 0x89, 0xC4]);
    }
    /// `lea rdx, [rsp+d]` / `lea rdi, [rsp+d]`.
    fn rdx_stack(&mut self, d: u8) {
        self.c.extend_from_slice(&[0x48, 0x8D, 0x54, 0x24, d]);
    }
    fn rdi_stack(&mut self, d: u8) {
        self.c.extend_from_slice(&[0x48, 0x8D, 0x7C, 0x24, d]);
    }
    /// `mov dword [rsp+d], v`.
    fn store32(&mut self, d: u8, v: u32) {
        self.c.extend_from_slice(&[0xC7, 0x44, 0x24, d]);
        self.c.extend_from_slice(&v.to_le_bytes());
    }
    fn sys(&mut self, nr: u32) {
        self.c.push(0xB8);
        self.c.extend_from_slice(&nr.to_le_bytes());
        self.c.extend_from_slice(&[0xCD, 0x80]);
    }
    /// `handle_read`/`handle_write` em `h` (rdi já posto), deslocamento `off`, buffer `[rsp+d]`.
    fn io(&mut self, nr: u32, off: u64, d: u8, len: u64) {
        self.rsi(off);
        self.rdx_stack(d);
        self.r10(len);
        self.sys(nr);
    }
    /// Se a condição (flags já postas) valer, pula o desvio de falha.
    fn fail_stub(&mut self, jcc: u8) {
        self.step += 1;
        self.c.extend_from_slice(&[jcc, 0x09, 0xBF]);
        self.c.extend_from_slice(&self.step.to_le_bytes());
        self.c.extend_from_slice(&[0x31, 0xC0, 0xCD, 0x80]);
    }
    fn expect(&mut self, v: i32) {
        self.c.extend_from_slice(&[0x48, 0x3D]);
        self.c.extend_from_slice(&v.to_le_bytes());
        self.fail_stub(0x74); // je
    }
    fn expect_positive(&mut self) {
        self.c.extend_from_slice(&[0x48, 0x85, 0xC0]); // test rax, rax
        self.fail_stub(0x7F); // jg
    }
    fn expect64(&mut self, v: u64) {
        self.imm64([0x48, 0xB9], v); // mov rcx, v
        self.c.extend_from_slice(&[0x48, 0x39, 0xC8]); // cmp rax, rcx
        self.fail_stub(0x74);
    }
    /// `mov eax, [rsp+d]` e compara com `v`.
    fn expect_stack32(&mut self, d: u8, v: u32) {
        self.c.extend_from_slice(&[0x8B, 0x44, 0x24, d]);
        self.c.push(0x3D);
        self.c.extend_from_slice(&v.to_le_bytes());
        self.fail_stub(0x74);
    }
    /// `movzx eax, word [rsp+d]` e compara com `v`.
    fn expect_stack16(&mut self, d: u8, v: u32) {
        self.c.extend_from_slice(&[0x0F, 0xB7, 0x44, 0x24, d]);
        self.c.push(0x3D);
        self.c.extend_from_slice(&v.to_le_bytes());
        self.fail_stub(0x74);
    }
    fn finish(mut self) -> Vec<u8> {
        self.c.extend_from_slice(&[0x31, 0xFF, 0x31, 0xC0, 0xCD, 0x80, 0x0F, 0x0B]); // exit(0)
        self.c
    }
}

/// Handles em ring 3 (H1): `Blob` (criar, gravar, `dup` só-leitura, negar, fechar, `info`) e, com a
/// capability `fs`, um arquivo da pasta pessoal (`h1.txt`: abrir, gravar, tamanho, ler, estender).
/// Sem a capability, `handle_open` deve ser recusado. Sai com 0 se tudo certo, senão com o passo.
pub fn handles(with_fs: bool) -> Vec<u8> {
    const ABCD: u32 = 0x6463_6261;
    const ALL: u64 = 15;
    let mut a = Asm::new();
    if !with_fs {
        a.store32(32, 0x742e_3168);
        a.store32(36, 0x7478);
        a.rdi_stack(32);
        a.rsi(6);
        a.rdx(7 | 0x100);
        a.sys(50);
        a.expect(-1);
        return a.finish();
    }
    a.store32(0, ABCD);
    // blob de 16 bytes com todos os direitos
    a.rdi(16);
    a.rsi(ALL);
    a.sys(44);
    a.expect_positive();
    a.save_rbx();
    a.rdi_rbx();
    a.io(49, 0, 0, 4);
    a.expect(4);
    // dup só com READ|DUP
    a.rdi_rbx();
    a.rsi(1 | 4);
    a.sys(45);
    a.expect_positive();
    a.save_r12();
    a.rdi_r12();
    a.io(49, 0, 0, 4);
    a.expect(-13); // sem WRITE
    a.rdi_r12();
    a.io(48, 0, 16, 4);
    a.expect(4);
    a.expect_stack32(16, ABCD); // o dup vê o mesmo objeto
    a.rdi_r12();
    a.sys(46);
    a.expect(0);
    a.rdi_r12();
    a.io(48, 0, 16, 4);
    a.expect(-9); // fechado
    a.rdi_rbx();
    a.sys(47);
    a.expect64((1 << 32) | ALL); // espécie Blob, todos os direitos
    // arquivo da pasta pessoal
    a.store32(32, 0x742e_3168); // "h1.t"
    a.store32(36, 0x7478); // "xt"
    a.rdi_stack(32);
    a.rsi(6);
    a.rdx(1 | 2 | 4 | 0x100);
    a.sys(50);
    a.expect_positive();
    a.save_rbx();
    a.rdi_rbx();
    a.io(49, 0, 0, 4);
    a.expect(4);
    a.rdi_rbx();
    a.sys(51);
    a.expect(4);
    a.store32(16, 0);
    a.rdi_rbx();
    a.io(48, 1, 16, 2);
    a.expect(2);
    a.expect_stack16(16, 0x6362); // "bc"
    a.rdi_rbx();
    a.io(49, 6, 0, 2); // além do fim: o arquivo cresce, com zeros no meio
    a.expect(2);
    a.rdi_rbx();
    a.sys(51);
    a.expect(8);
    a.finish()
}
