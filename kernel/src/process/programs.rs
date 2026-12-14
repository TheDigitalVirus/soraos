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
    /// `mov rdi, [rsp+d]` / `mov rsi, [rsp+d]` / `mov [rsp+d], rax`.
    fn rdi_slot(&mut self, d: u8) {
        self.c.extend_from_slice(&[0x48, 0x8B, 0x7C, 0x24, d]);
    }
    fn rsi_slot(&mut self, d: u8) {
        self.c.extend_from_slice(&[0x48, 0x8B, 0x74, 0x24, d]);
    }
    fn store_rax(&mut self, d: u8) {
        self.c.extend_from_slice(&[0x48, 0x89, 0x44, 0x24, d]);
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

/// Primeiro handle de um processo recém-criado (época 1, índice 0).
const FIRST_HANDLE: u64 = (1 << 32) | 1;

/// Memória compartilhada (G1): mapeia o handle 1 (já posto pelo kernel) com leitura e escrita e
/// grava duas palavras em páginas diferentes. Sai com 0 se tudo certo.
pub fn shared_writer() -> Vec<u8> {
    let mut a = Asm::new();
    a.rdi(FIRST_HANDLE);
    a.rsi(3); // leitura e escrita
    a.sys(57);
    a.expect_positive();
    a.save_rbx();
    a.c.extend_from_slice(&[0xC7, 0x03]); // mov dword [rbx], 0x11223344
    a.c.extend_from_slice(&0x1122_3344u32.to_le_bytes());
    a.c.extend_from_slice(&[0xC7, 0x83, 0x00, 0x10, 0x00, 0x00]); // mov dword [rbx+0x1000], 0x55667788
    a.c.extend_from_slice(&0x5566_7788u32.to_le_bytes());
    a.finish()
}

/// Lê a memória compartilhada escrita por `shared_writer` (handle só de leitura): a escrita é
/// negada, o mapeamento só de leitura vê os dados do outro processo, e `handle_unmap` vale uma vez.
pub fn shared_reader() -> Vec<u8> {
    let mut a = Asm::new();
    a.rdi(FIRST_HANDLE);
    a.rsi(3);
    a.sys(57);
    a.expect(-13); // sem o direito WRITE
    a.rdi(FIRST_HANDLE);
    a.rsi(1);
    a.sys(57);
    a.expect_positive();
    a.save_rbx();
    // espera a segunda palavra aparecer: yield; mov eax,[rbx+0x1000]; test eax,eax; jz espera
    a.c.extend_from_slice(&[0xB8, 2, 0, 0, 0, 0xCD, 0x80]);
    a.c.extend_from_slice(&[0x8B, 0x83, 0x00, 0x10, 0x00, 0x00]);
    a.c.extend_from_slice(&[0x85, 0xC0, 0x74, 0xEF]);
    a.c.extend_from_slice(&[0x89, 0x44, 0x24, 0x14]); // mov [rsp+20], eax
    a.c.extend_from_slice(&[0x8B, 0x03, 0x89, 0x44, 0x24, 0x10]); // mov eax,[rbx]; mov [rsp+16], eax
    a.expect_stack32(16, 0x1122_3344);
    a.expect_stack32(20, 0x5566_7788);
    a.rdi_rbx();
    a.sys(58);
    a.expect(0);
    a.rdi_rbx();
    a.sys(58);
    a.expect(-1); // já desmapeado
    a.finish()
}

/// Objeto passado pelo IPC (G1, 3b): cria um canal, um objeto `Shared` com um valor, envia-o pelo
/// canal com direitos reduzidos (só leitura), recebe-o do outro lado (laço no mesmo processo) e
/// confere espécie, direitos, mapeamento e que `TRANSFER` não foi herdado.
pub fn ipc_object() -> Vec<u8> {
    const VALUE: u32 = 0xCAFE_BABE;
    let mut a = Asm::new();
    a.sys(30); // ipc_channel → ponta a << 32 | ponta b
    a.save_rbx();
    a.save_r12();
    a.c.extend_from_slice(&[0x48, 0xC1, 0xEB, 0x20]); // shr rbx, 32
    a.c.extend_from_slice(&[0x45, 0x89, 0xE4]); // mov r12d, r12d
    a.rdi(4096);
    a.rsi(15); // todos os direitos
    a.sys(56);
    a.expect_positive();
    a.store_rax(64);
    a.store32(0, VALUE);
    a.rdi_slot(64);
    a.io(49, 0, 0, 4);
    a.expect(4);
    // envia só com READ
    a.rdi_rbx();
    a.rsi_slot(64);
    a.rdx(1);
    a.sys(59);
    a.expect(0);
    // recebe do outro lado
    a.rdi_r12();
    a.rsi(1000);
    a.sys(60);
    a.expect_positive();
    a.store_rax(72);
    a.rdi_slot(72);
    a.sys(47);
    a.expect64((3 << 32) | 1); // espécie Shared, só READ
    // mapear para escrita é negado; para leitura vê o valor
    a.rdi_slot(72);
    a.rsi(3);
    a.sys(57);
    a.expect(-13);
    a.rdi_slot(72);
    a.rsi(1);
    a.sys(57);
    a.expect_positive();
    a.save_rbx();
    a.c.extend_from_slice(&[0x8B, 0x03, 0x89, 0x44, 0x24, 0x10]); // eax = [rbx]; [rsp+16] = eax
    a.expect_stack32(16, VALUE);
    // sem TRANSFER no handle recebido: não dá para passar adiante (rbx já foi sobrescrito: use r12)
    a.rdi_r12();
    a.rsi_slot(72);
    a.rdx(15);
    a.sys(59);
    a.expect(-1);
    a.finish()
}

/// Processo de exibição: mapeia o framebuffer, pinta o pixel (0, 0) e confere que o mapeamento não
/// pode ser desfeito por `mem_unmap` nem repetido.
pub fn fb_paint() -> Vec<u8> {
    let mut a = Asm::new();
    a.rdi_stack(16);
    a.sys(61);
    a.expect_positive();
    a.save_rbx();
    a.c.extend_from_slice(&[0xC7, 0x03]); // mov dword [rbx], 0x00FF8040
    a.c.extend_from_slice(&0x00FF_8040u32.to_le_bytes());
    a.rdi_rbx();
    a.rsi(4096);
    a.sys(43); // mem_unmap no framebuffer: recusado
    a.expect(-1);
    a.rdi_stack(16);
    a.sys(61); // de novo: recusado
    a.expect(-1);
    a.finish()
}

/// Sem permissão de exibição: `fb_map` e `input_grab` são negados.
pub fn fb_denied() -> Vec<u8> {
    let mut a = Asm::new();
    a.rdi_stack(16);
    a.sys(61);
    a.expect(-1);
    a.sys(62);
    a.expect(-13);
    a.finish()
}

/// Processo de exibição que assume a entrada e confere uma tecla e um movimento do ponteiro.
pub fn input_sink() -> Vec<u8> {
    let mut a = Asm::new();
    a.sys(62);
    a.expect(0);
    a.rdi_stack(16);
    a.rsi(5000);
    a.sys(27);
    a.expect(1);
    a.expect_stack32(16, 0); // KeyDown
    a.expect_stack32(20, 0); // sem superfície
    a.expect_stack32(24, 0x04); // HID da tecla A
    a.rdi_stack(16);
    a.rsi(5000);
    a.sys(27);
    a.expect(1);
    a.expect_stack32(16, 2); // PointerMove
    a.expect_stack32(28, 10);
    a.expect_stack32(32, 20);
    a.finish()
}
