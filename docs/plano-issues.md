# Plano para os issues abertos — Line Quota

Análise de 30/11/2026 sobre `main` (`b4b2a92`, v0.2.4). 24 issues abertos (#4 a #27).

Esforço: **P** pequeno, **M** médio, **G** grande.

## Estado de partida

- `cargo test --workspace`: 117 testes passam.
- `cargo clippy --workspace --all-targets -- -D warnings`: **falha** (37 pontos de aviso).
- `cargo fmt --all -- --check`: **falha** (662 trechos).
- Não existe `.github/` em `main`.

## Antes de tudo: o branch `for-ai-fixes`

Branch local, não publicado, com 7 commits de 25/11 (24 arquivos, +629/−358), aberto no worktree `~/.local/share/opencode/worktree/824714/proud-comet`.

**Veredito: não fazer merge.** Partir de `main` e trazer só os trechos abaixo.

Os 7 commits compilam e passam nos testes (117 na `main`, 120 na ponta). Todos falham em `clippy -D warnings` e em `fmt --check`, como a `main`. Sozinhos sobre a `main`, `236aee4`, `2288c21` e `1ffc48e` conflitam.

### Aproveitar

| Issue | Origem | Condição antes de entrar na `main` |
|---|---|---|
| #17 | `c15a8a0` | Nenhuma obrigatória. Passa a recusar `https://0.0.0.0` e `https://[::]`. |
| #14 | `c15a8a0` | Pode entrar como está, mas o issue só fecha com `now_ms()` e as 3 contas de "agora" que sobraram. |
| #22 | `c15a8a0` | Corrigir: `thresholds = []` volta ao padrão (regressão); recusar 0; testar vazio e NaN. |
| #26 (só a busca paralela) | `c15a8a0` | Corrigir o comentário sobre o Claude. Recomendado: buscar Codex e OpenCode em ordem, na mesma thread (evita aviso duplicado raro). Não fecha o issue. |
| #19 (painel em `flyout.rs`) | `1ffc48e` | Recorte regenerado da `main`; só movimentação. Extração parcial. |
| #8 (só o cadeado) | `221fa30` | Alinhar o limiar com o "100%" exibido, considerar janela oculta e Antigravity, mais testes. O desenho do cadeado foi conferido fora da tela. |
| #24 (base do workflow) | `c15a8a0` | Remover o job `fmt`, limpar o clippy antes de `-D warnings`, usar `--locked` e declarar `permissions`. |

### Não aproveitar

| Issue | Por quê |
|---|---|
| #5 | A segunda janela cai em cima da primeira; segundo ícone na bandeja. |
| #6 | O percentual continua repetido nos dois cantos. |
| #7 | Piora: uma escrita isolada gera "tarefa concluída" falso; turnos longos ainda avisam várias vezes. |
| #9 | Esconde com tela cheia em qualquer monitor e o widget reaparece quando o foco vai para o outro. Só o ponto de integração em `relayout` serve de referência. |
| #12 (commit e rascunho) | As cotas ficam com o mesmo ícone, sem identificação; o rascunho não commitado não compila. |
| #15 | A corrida continua (reproduzida). |
| #16 | Como está, é regressão: com o Antigravity fechado, o token de um arquivo antigo pode ir a outro serviço e a barra mostrar erro. Só entra com validação do processo. |
| #18 | Correto, mas sem ganho; o issue é para fechar. |
| #20 | O mesmo comentário colado em 56 pontos, falso em alguns. |
| #21 | O aviso dispara com `bar_style = "ring"` e não aparece no executável. |
| #23 | O comentário manda usar uma feature que não existe. |
| #25 | Exige Rust 1.80 (o piso é 1.88) e dá aviso falso de `rc.exe`. |
| #27 | `redirects(0)` não foi adicionado. |

### Patches já separados

Na revisão foram montados 7 patches sobre a `main` (#14, #17, #22, #26, #16, #8, #19), numa pasta temporária fora do repositório. Juntos aplicavam e passavam 119 testes, sem aviso novo do clippy. São o código do branch **sem as correções acima**, e o do #16 não deve ser aplicado. #14 e #22 já foram refeitos na onda 1.

## Bug grave sem issue: o `config.toml` pode ser apagado

Prioridade 1 (perda de dados). `crates/app/src/main.rs:42-54` e `crates/ui/src/win.rs:997`.

- Um erro de digitação faz o app carregar os padrões; a primeira gravação sobrescreve o arquivo.
- **Abrir config.toml** grava *antes* de abrir o Bloco de Notas: quem vai corrigir o erro encontra o arquivo já substituído.
- Arquivo salvo em UTF-16 ou ANSI com acento é tratado como inexistente e sobrescrito **na inicialização**.
- Um provedor desconhecido em `provider_order` invalida a config inteira.

Correção (P): criar o arquivo só em `NotFound`; não gravar por cima de arquivo que não foi lido; gravar via temporário + rename; ignorar provedor desconhecido; mostrar o erro ao recarregar.

## 1. Dá para arrumar (10)

| Issue | Esforço | O que fazer | Ressalva |
|---|---|---|---|
| **#24** CI | P | Corrigir os avisos do clippy e criar workflow Windows com clippy e testes. Sem job de fmt. | **Não usar `clippy --fix` sem revisar:** em 4 pontos ele troca `MAKEINTRESOURCE(1)` por `ptr::dangling` e os ícones somem sem teste falhar. Usar `ptr::without_provenance(1)`. Só se comprova com push. |
| **#22** limiares | P | `normalize()`: só valores finitos em (0, 100], ordenados, sem repetição. | Lista vazia continua vazia (desliga só os avisos de limiar). |
| **#14** `now_secs` | P | Centralizar em `lq-core`. São 6 cópias, não 4. | Não há risco em 2038. Fazer antes dos demais ajustes nos providers. |
| **#25** toolchain | P | `rust-version = "1.88"` no workspace e README. | 1.88 vem dos manifestos das dependências; não foi compilado com ela. A checagem de `rc.exe` proposta daria alarme falso. |
| **#6** notificação | P | Esquerda 5 h, direita semanal/mensal. Ajustar também o botão de teste. | Com um limite só, mostrar à direita o tempo até renovar. Corrigir junto a concordância nos avisos do Antigravity. |
| **#15** tokens | P | Ler a geração **antes** de `load()`; conferir e gravar sob o mesmo lock; incrementar dentro do lock. Limpar o uso da conta antiga no logout. | A solução do issue não fecha a corrida. O "problema 2" (Cursor) é falso. |
| **#17** URL do Codex | P | Parser `url`, aceitar `[::1]`, recusar credenciais, barra invertida e caracteres de controle. | O bypass descrito não existe; existe outro, em HTTPS, de baixo impacto. |
| **#16** `hub_*.json` | P | Tentar candidatos do mais novo ao mais antigo, validando **qual processo** é o PID antes de conectar ou enviar o token. | Só "PID vivo" não basta: um arquivo antigo daqui aponta para um PID hoje usado pelo `svchost.exe`. Ordenar pelo nome não funciona (o nome é a porta). |
| **#26** atualização | M | Agenda por provedor, gatilho ao abrir o Antigravity, tirar a rede do Claude da thread de 2 s, recuo em 429, manter o último valor em falha transitória. | Codex e OpenCode agendados juntos, senão duplicam aviso. Cadência curta para APIs externas é decisão (ver abaixo). |
| **#7** OpenCode | M | Usar `time_busy`/`time_idle` em vez da idade do WAL; aplicar ideia equivalente ao Codex, que usa a mesma heurística. | **Fazer um teste ao vivo antes:** não está provado que `time_busy` é gravado no início do turno. Tratar sessão presa (processo morto; `time_suspended`). |

## 2. Dá para arrumar, mas precisa de decisão sua (8)

| Issue | Esforço | Decisão (recomendação entre parênteses) |
|---|---|---|
| **#4** pasta de instalação | M–G | Antes, e sem decisão: a desinstalação usa `rmdir /S /Q` na pasta inteira; passar a apagar só os nossos arquivos (P). Depois: quais pastas aceitar e se a atualização pode mudar de pasta. (Só no instalador, sempre em subpasta `LineQuota`.) |
| **#9** tela cheia | M | Ocultar, sobrepor ou mover de monitor. (Ocultar no mesmo monitor, com opção.) A detecção precisa ignorar pequenas janelas sempre no topo, parar na área de trabalho e não contar as janelas do próprio app. |
| **#13** suavização | M | Opção ou sempre ligada. (GDI+ ligado; descartar o supersampling.) GDI+ funcionou com o truque de transparência em duas passagens, sem `CompositingQualityHighQuality` nem correção gama. |
| **#8** cadeado | M | Só semanal/mensal ou também 5 h; o que fazer no Antigravity com esgotamento parcial. (Semanal/mensal; marcar só a cota esgotada.) O texto deve dizer "limite esgotado": o app não sabe se há créditos extras. |
| **#12** ícones do Antigravity | M | Como distinguir Claude semanal de Claude 5 h num ícone de ~10 px. "Só gráfico, sem letras" **já existe** (desmarcar "Mostrar rótulos"), mas vale para todos os provedores. |
| **#5** dois monitores | G | Todos ou escolher; posição por monitor. (Opção "Todos", mesmo conteúdo.) Exige estado por janela, inclusive nas Configurações. Risco alto. |
| **#10** espaçamento | P–M | Perguntar qual distância incomoda. Hipótese mais forte: a reserva fixa antes do relógio na barra secundária (150 px a 125%). Não achei erro de DPI entre os itens. |
| **#19** dividir `win.rs` | M | Quando fazer. São 1.613 linhas, não ~2.100. (Antes das funções novas de interface, só movendo código.) |

## 3. Só em parte (3)

| Issue | O que dá | O que não vale ou não existe |
|---|---|---|
| **#20** comentários SAFETY | Comentar os pontos com invariantes reais (DPAPI, área de transferência, callbacks). | Handle nulo no Win32 retorna erro, não é comportamento indefinido. Comentar ~109 pontos rende pouco. |
| **#23** `winsqlite3` | Manter `bundled`, documentar no `Cargo.toml` e fechar. | A feature `winsqlite3` **não existe** nas versões usadas. Um desvio via `SQLITE3_LIB_DIR` economizou ~1 MB num binário mínimo, mas é frágil. |
| **#27** guarda-chuva | `redirects(0)` no Codex tratando 3xx como erro; corrigir o ramo morto no Cursor. Fechar apontando para os demais. | O `Authorization` **não** vaza em redirect (testado); só o `ChatGPT-Account-Id` é repassado. Micro-otimizações não compensam. |

## 4. Não vale a pena (2)

- **#18** `ordered_providers` O(n²): a lista interna tem no máximo 5 itens. Fechar.
- **#21** alias `ring`: o campo e o alias nasceram no mesmo commit; quase ninguém é afetado, e a solução proposta daria falso positivo com `bar_style = "ring"`. Fechar. Corrigir só os comentários desatualizados em `config.rs`.

## 5. Não dá agora (1)

- **#11** Linux e macOS: cerca de metade do código de produção é exclusiva do Windows (toda a interface e o instalador). Seria outro projeto de interface por sistema e não há onde testar. Marcar como longo prazo.

## Outros achados sem issue

| Prioridade | Achado | Onde tratar |
|---|---|---|
| Alta | Config apagada | issue novo, onda 1 |
| Média | Uso da conta antiga continua após logout | #15 |
| Média | Rede do Claude na thread de 2 s congela o widget | #26 |
| Média | Atividade do Codex com a mesma heurística do #7; data de arquivo defasada via `DirEntry::metadata` | #7 |
| Baixa | Cota de 5 h do Gemini, se existir, apareceria como semanal (falta resposta real) | issue novo; antes do #8 |
| Baixa | Diálogos de instalação e instalador sem tratar DPI | issue novo |
| Baixa | Posição "Livre" salva em pixels físicos | #5 / #10 |
| Baixa | `chatgpt_base_url` com comentário na linha é ignorado | #17 |

## Ordem sugerida

0. **Decisões:** tabela da seção 2, cadência remota do #26, teste ao vivo do #7.
1. **Base — feita no branch `base-onda-1` em 30/11:** #24, config apagada, #22, comentários do #21, #14, #25 e #23. Clippy sem avisos e 128 testes passam. Falta: comprovar o CI e o Rust 1.88 com um push, e testar os avisos de config no app.
2. **Correções:** #16 → #26; #17 + #27; #15; #6; desinstalação segura do #4; #7 após o teste. — #15, #17, #27, #6 e a desinstalação segura do #4 feitos no branch `onda-2`; faltam #16, #26 e #7.
3. **Estrutura:** #19 → #20. Em paralelo: escolha de pasta do #4.
4. **Interface, em série:** #13 → #8 → #12; depois #9.
5. **Multimonitor:** #5 → #10, com uma única migração da posição salva.

## O que não foi verificado

- O app e o instalador não foram executados.
- Nenhum turno real do OpenCode; o Antigravity estava fechado.
- O CI remoto só se comprova com push no GitHub. A checagem MSRV local `cargo +1.88.0 check --workspace --all-targets --locked` passou em 18/12/2026.
- #5 e #10 precisam de teste com dois monitores; #9 não foi testado com Win+D ou menu Iniciar abertos.
- #12/#13 dependem de inspeção visual em tamanho real, DPI e fontes usados pelo usuário.
- Para #7 e #16 foram lidos, sem alterar, horários e status do banco do OpenCode, horários das sessões do Codex e os `hub_*.json`.

## Auditoria de implementação — 18/12/2026

Esta seção registra o estado do código local revisado após as correções, não o estado do GitHub. O inventário de issues continua sendo a fotografia de 30/11/2026; sem acesso confirmado ao GitHub não afirmo que a lista de issues abertos ainda seja a mesma.

### Correções objetivas cobertas localmente

- **#6:** pares de alertas para limites de 5 h/semanal ou mensal; Antigravity identifica as cotas Claude; teste de notificação sem parear falsamente 5 h com semana/mês.
- **#8:** cadeado só para cotas semanais/menais selecionadas, incluindo as cotas esgotadas do Antigravity; limiar acompanha o arredondamento percentual exibido.
- **#9 (tentativa, precisa de validação):** opção persistente de ocultar em tela cheia; detecção usa o monitor selecionado e janela cobrindo monitor/barra, e exclui janela do widget e superfícies comuns do shell. Testar OpenCode fullscreen, Win+D, menu Iniciar e outras telas é obrigatório antes de considerar resolvido.
- **#16:** seleção do daemon Antigravity tenta arquivos por modificação mais recente e verifica que o PID pertence a `antigravity.exe` antes de usar a porta/token.
- **#15:** geração de login/logout sincronizada e descarte do snapshot OAuth da conta anterior; leitura do snapshot verifica geração antes de retornar dado.
- **#17/#27:** parser URL seguro e redirects desativados no Codex; casos de redirect e base URL cobertos por testes.
- **#22, #14, #24, #25, #23:** configuração de limiares, tempo comum, workflow CI, piso da toolchain e dependência SQLite já constam do código/manifestos. A checagem local Rust 1.88 passou; o CI remoto ainda depende de push.
- **#26 (parcial):** polling por provedor, consultas em threads isoladas, preservação do último dado em erro transitório, backoff e prevenção de workers duplicados. Requer revisão em runtime; issues do inventário podem ter novas condições.
- **#7 (heurística alterada, não comprovada):** OpenCode usa `time_busy/time_idle` com expiração e Codex combina idade recente do arquivo com eventos de conclusão. Isso continua sendo inferência: formatos reais, semântica dos eventos e detecção de sessão suspensa precisam ser confirmados num turno ao vivo; não declarar resolvido antes disso.
- **#4 (parcial):** seleção de pasta e remoção segura dos arquivos do app existentes; falta executar visualmente instalador/desinstalador e conferir atualização em pastas distintas.

### Ainda sem solução integral / dependentes de decisão ou teste

- **#5:** seleção de um monitor é implementada; falta teste funcional com dois monitores, inclusive configurações/flyout e persistência após reinício.
- **#10:** espaçamento exige identificação visual do alvo e teste com duas barras; hipótese anterior era reserva fixa na barra secundária.
- **#12:** rótulos curtos implementados respeitando “Mostrar rótulos”; falta validar legibilidade em escala real.
- **#13:** antialias GDI está sempre ativo; falta inspeção visual em DPI/fontes diferentes.
- **#19 (parcial):** extraídos `win/monitor.rs`, `win/autostart.rs` e `win/registry_install.rs`, mantendo os pontos de entrada usados pelo app. Permanecem UI, renderização e callbacks em `win.rs`.
- **#20 (parcial, revisão localizada):** revisados ponteiros de enumeração de monitor/fontes, buffer DIB, clipboard e registros; acrescentados comentários SAFETY nos limites FFI mais relevantes. A leitura clipboard agora trata bloco zero sem formar slice de ponteiro nulo; a escrita preserva clipboard se `EmptyClipboard` falha e libera HGLOBAL se a transferência falha. Pintura do flyout/faixa de ordem e renderização tratam falhas de criação do DC/bitmap/fonte sem usar handles nulos. Isso não constitui auditoria linha a linha de todas as chamadas Win32; callbacks/UI ainda precisam de testes reais.
- **#11:** Linux/macOS não suportados nesta versão.
- **#9:** código implementado localmente, mas bug reportado pelo usuário segue aberto até novo teste da versão atual.
- Issues devem ser reconciliados com GitHub atualizado; não há push nem confirmação CI remota.

### Decisões do usuário — continuação

Em 18/12/2026, o usuário autorizou: #5 exibir o widget em um único monitor escolhido; #13 suavização sempre ligada; #12 rótulos curtos (`Gm`, `Cl 7d`, `Cl 5h`) quando rótulos estiverem ativos; #19 extrair módulos sem mudanças de comportamento. Essas decisões removem o bloqueio de escopo, mas não substituem testes visuais/funcionais de Windows.

### Rechecagem após decisões

- #5 já tem seleção de monitor no modelo, no menu e nas configurações; ainda é necessário conferir que o monitor escolhido governa toda a experiência, inclusive menus/flyout e reinício.
- #12 os rótulos curtos `Gm`, `Cl 7d` e `Cl 5h` são mostrados quando “Mostrar rótulos” está ligado, inclusive nos medidores separados. O usuário confirmou esse comportamento; validar legibilidade visual.
- #13 suavização de texto está sempre ligada via `ANTIALIASED_QUALITY` em `CreateFontW`; o renderizador usa duas passagens GDI para obter alpha. Não adicionar outra API sem evidência de melhoria; validar visualmente em DPI diferente.
- #19 (parcial): enumeração de monitores em `monitor.rs`; autostart em `autostart.rs`; entradas de desinstalação em `registry_install.rs`. `win.rs` ainda contém os demais subsistemas e callbacks; continuar em extrações pequenas com validação após cada etapa.
- #20 (parcial): comentários SAFETY localizados cobrem LPARAMs dos callbacks de fonte, monitor, tema, faixa de ordem e guia de cookie; buffers DIB/clipboard/registro e checagens de alocação em pintura foram revisados. Clipboard inválido/falha de alocação agora aborta sem manipular handle nulo. Ainda não é auditoria de cada chamada Win32; validar fluxos no Windows e revisar outros blocos unsafe.
- #10 posição/espaçamento: verificar os cálculos e identificar qualquer reserva/offset fixo que contradiga a hipótese do relatório; não alterar geometria sem alvo de tela reproduzível.


