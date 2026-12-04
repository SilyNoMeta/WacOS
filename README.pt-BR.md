 <div align="center">

<img src="docs/logo-256.png" alt="Logo do WacOS" width="128" height="128">

# WacOS

**macOS sobre o Windows 11: barra de menus, Dock, Finder, Spotlight, Central de Controle e Liquid Glass, em Rust nativo.**

[![Stars](https://img.shields.io/github/stars/renzyxx/WacOS?style=flat&logo=github&label=Stars)](https://github.com/renzyxx/WacOS/stargazers)
[![Forks](https://img.shields.io/github/forks/renzyxx/WacOS?style=flat&logo=github&label=Forks)](https://github.com/renzyxx/WacOS/network/members)
[![Downloads](https://img.shields.io/github/downloads/SilyNoMeta/WacOS/total?style=flat&label=Downloads&color=brightgreen)](https://github.com/SilyNoMeta/WacOS/releases)
[![Latest release](https://img.shields.io/github/v/release/SilyNoMeta/WacOS?style=flat&label=Release)](https://github.com/SilyNoMeta/WacOS/releases)
[![Build](https://img.shields.io/github/actions/workflow/status/renzyxx/WacOS/build.yml?branch=main&style=flat&label=Build)](https://github.com/renzyxx/WacOS/actions/workflows/build.yml)
![Windows 11](https://img.shields.io/badge/Windows-11-0078D4?style=flat&logo=windows11&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-native-B7410E?style=flat&logo=rust&logoColor=white)

[![Download WacOS](https://img.shields.io/badge/DOWNLOAD-WacOS_for_Windows_11-0A84FF?style=for-the-badge&logo=windows11&logoColor=white)](https://github.com/SilyNoMeta/WacOS/releases)
[![Join the WacOS Discord](https://img.shields.io/badge/DISCORD-Join_us-5865F2?style=for-the-badge&logo=discord&logoColor=white)](https://discord.gg/bDVydgSKPv)
[![Buy me a coffee](https://img.shields.io/badge/BUY_ME_A_COFFEE-renzyx-FFDD00?style=for-the-badge&logo=buymeacoffee&logoColor=black)](https://buymeacoffee.com/renzyx)

</div>

O WacOS funciona sobre o Windows (com o mesmo kernel, drivers e aplicativos) e substitui os elementos com os quais você interage visualmente: a barra de menus, o Dock, o Finder, o Spotlight, a Central de Controle, a Central de Notificações, o Mission Control, o Launchpad, as barras de título das janelas e um conjunto de aplicativos integrados. Escolha o novo visual do macOS 27 **Golden Gate**, o visual do macOS Tahoe com Liquid Glass, o visual do macOS Sequoia ou o clássico visual Aqua do **Mac OS X Leopard** (2007).

Tudo é desenvolvido em Rust nativo (Win32, Direct2D, DirectComposition). Sem Electron e sem visualizações da Web. Utiliza cerca de 750 MB de RAM e menos de 1% de CPU em uma área de trabalho de 3440×1440.

https://github.com/user-attachments/assets/02e58b90-9ccb-4b63-852a-8c0ebd2c3375

**Conteúdo:** [Capturas de tela](#capturas-de-tela) · [Recursos](#recursos) · [Siri com IA](#siri-com-ia) · [Instalação](#instalação) · [É seguro?](#é-seguro) · [Roteiro](#roteiro) · [Apoie o projeto](#apoie-o-projeto) · [Compilação](#compilação) · [Licença](#licença)

## Capturas de tela

Quatro temas disponíveis em Ajustes do Sistema > Aparência > Tema. A troca de temas nunca altera seu papel de parede.

### 1. macOS 27 Golden Gate (novo)

O visual mais recente, inspirado nas capturas de tela do macOS 27 da Apple: Liquid Glass fosco nas janelas, menus e no Dock, barras de ferramentas unificadas, ícones do macOS 27 e o papel de parede Golden Gate.

![Área de trabalho do WacOS no tema macOS 27 Golden Gate](docs/screenshots/golden-gate-desktop.png)

| | |
|---|---|
| ![Quick Look, Golden Gate](docs/screenshots/golden-gate-quick-look.png) **Quick Look** reproduz vídeos e músicas, com cabeçalho fosco e animação de abertura e fechamento | ![Photos, Golden Gate](docs/screenshots/golden-gate-photos.png) **Fotos** com pesquisa |
| ![Finder, Golden Gate](docs/screenshots/golden-gate-finder.png) **Finder** | ![System Settings, Golden Gate](docs/screenshots/golden-gate-system-settings.png) **Ajustes do Sistema** > Aparência, para todos os temas |
| ![Notes, Golden Gate](docs/screenshots/golden-gate-notes.png) **Notas** | ![Calendar, Golden Gate](docs/screenshots/golden-gate-calendar.png) **Calendário** |
| ![Reminders, Golden Gate](docs/screenshots/golden-gate-reminders.png) **Lembretes** | ![Music, Golden Gate](docs/screenshots/golden-gate-music.png) **Música** com pesquisa |
| ![Clock, Golden Gate](docs/screenshots/golden-gate-clock.png) **Relógio** com horários do nascer e do pôr do sol | ![Weather, Golden Gate](docs/screenshots/golden-gate-weather.png) **Clima** |
| ![Activity Monitor, Golden Gate](docs/screenshots/golden-gate-activity-monitor.png) **Monitor de Atividade** | ![Preview, Golden Gate](docs/screenshots/golden-gate-preview.png) **Pré-Visualização** |
| ![Calculator, Golden Gate](docs/screenshots/golden-gate-calculator.png) **Calculadora** | ![Terminal, Golden Gate](docs/screenshots/golden-gate-terminal.png) **Terminal** |
| ![TextEdit, Golden Gate](docs/screenshots/golden-gate-textedit.png) **TextEdit** | |

Também são novidades deste tema: QuickTime Player com uma barra de título fosca sobre o vídeo, opção para ocultar os ícones da área de trabalho, **Editar Widgets…** no menu da área de trabalho, possibilidade de clicar na faixa vazia ao lado do Dock para mostrar a área de trabalho, tratamento de Win+D pelo shell, notificações agrupadas que abrem ao serem clicadas e efeito de vidro mais suave sobre papéis de parede animados.

### Liquid Glass em movimento

Vidro real sobre o que estiver atrás dele, em tempo real: refração, aberração cromática e o efeito fosco de cada tema.

![Uma janela passando atrás do Dock](docs/screenshots/liquid-glass-dock.gif)

| | |
|---|---|
| ![Seletor de aplicativos sobre conteúdo em movimento](docs/screenshots/liquid-glass-alt-tab.gif) **Seletor de aplicativos** (Alt+Tab) | ![Central de Controle sobre conteúdo em movimento](docs/screenshots/liquid-glass-control-center.gif) **Central de Controle** |

### 2. macOS Tahoe (Liquid Glass)

O visual do macOS 26: Liquid Glass transparente com refração real e aberração cromática.

![Área de trabalho do WacOS no tema Tahoe](docs/screenshots/desktop.png)

| | |
|---|---|
| ![Central de Controle em Liquid Glass](docs/screenshots/control-center.png) **Central de Controle** em Liquid Glass, com refração real e aberração cromática | ![Central de Notificações](docs/screenshots/notification-center.png) **Central de Notificações** com widgets |
| ![Spotlight](docs/screenshots/spotlight.png) **Spotlight** | ![Modo Aplicativos do Spotlight](docs/screenshots/spotlight-apps.png) **Aplicativos** (modo Apps do Spotlight, com categorias) |
| ![Finder](docs/screenshots/finder.png) **Finder** | ![Ajustes do Sistema](docs/screenshots/system-settings.png) **Ajustes do Sistema** |
| ![Monitor de Atividade](docs/screenshots/activity-monitor.png) **Monitor de Atividade** | ![Forçar Encerramento de Aplicativos](docs/screenshots/force-quit.png) **Forçar Encerramento de Aplicativos** (Ctrl+Alt+Esc) |
| ![Alerta do macOS](docs/screenshots/alert.png) As caixas de mensagem do Windows se transformam em **alertas do macOS** | ![Estilos dos ícones do Dock](docs/screenshots/dock-icon-styles.png) **Estilos dos ícones do Dock**: Padrão, Escuro, Transparente e Colorido |

### 3. macOS Sequoia

O mesmo shell com o visual do macOS 15 (Ajustes do Sistema > Aparência > Tema).

![Área de trabalho do WacOS no tema Sequoia](docs/screenshots/sequoia-desktop.png)

| | |
|---|---|
| ![Central de Controle, Sequoia](docs/screenshots/sequoia-control-center.png) **Central de Controle** | ![Central de Notificações, Sequoia](docs/screenshots/sequoia-notification-center.png) **Central de Notificações** |
| ![Launchpad](docs/screenshots/sequoia-launchpad.png) **Launchpad** | ![Spotlight, Sequoia](docs/screenshots/sequoia-spotlight.png) **Spotlight** |
| ![Finder, Sequoia](docs/screenshots/sequoia-finder.png) **Finder** | ![Ajustes do Sistema, Sequoia](docs/screenshots/sequoia-system-settings.png) **Ajustes do Sistema** com os papéis de parede do Sequoia |

### 4. Mac OS X Leopard (novo)

O visual Aqua de 2007, desenhado do zero (sem reutilizar elementos dos temas modernos): prateleira 3D brilhante do Dock com reflexos, barra de menus translúcida, botões em gel, janelas de metal escovado, Cover Flow no Finder, Preferências do Sistema organizadas como no 10.5, Quick Look como um HUD escuro, Dashboard, Spaces, Time Machine e o cursor do Leopard (seu cursor anterior é restaurado quando você troca de tema).

![Dock, Leopard](docs/screenshots/leopard-dock.png)

| | |
|---|---|
| ![Finder com Cover Flow, Leopard](docs/screenshots/leopard-finder.png) **Finder** com Cover Flow | ![Preferências do Sistema, Leopard](docs/screenshots/leopard-system-preferences.png) **Preferências do Sistema** |
| ![Quick Look, Leopard](docs/screenshots/leopard-quick-look.png) HUD do **Quick Look** | ![Sobre Este Mac, Leopard](docs/screenshots/leopard-about.png) **Sobre Este Mac** com as especificações reais do seu PC |

## Recursos

- **Barra de menus** com os menus reais do aplicativo ativo, menu Apple, ícones de status e bandeja do sistema. Clique
  no nome da mesa atual para trocar de mesa. Abra o menu **»** e arraste um ícone de notificação para a barra para
  fixá-lo. Em **Ajustes do Sistema > Central de Controle**, escolha como os ícones de notificação aparecem, ative os
  indicadores de CPU, GPU, RAM, Disco, Rede e Energia individualmente ou mova a barra para a **parte inferior,
  ao lado do Dock**. Rede mostra as taxas de download e upload. Energia mostra uma estimativa de impacto em pontos,
  inclusive em PCs de mesa. Clique em um indicador para abrir a aba correspondente no Monitor de Atividade.
- **Menu de Captura de Tela** na barra de menus, ativado em **Ajustes do Sistema > Central de Controle**. Capture
  a tela inteira, uma janela ou uma região em PNG, ou grave a tela inteira ou uma região em MP4. Use o indicador
  vermelho para parar a gravação. Abra, altere ou restaure separadamente as pastas para PNG e MP4 no menu. Os
  destinos iniciais são as pastas de capturas de tela e de gravações do Windows, inclusive se redirecionadas.
- **Dock** com ampliação dos ícones, indicadores de aplicativos em execução, pilhas (Downloads), janelas minimizadas e Lixeira. Posicione-o na **parte inferior, à esquerda ou à direita**, oculte-o permanentemente ou apenas quando uma janela encostar nele (**ocultação inteligente**) e personalize o espaçamento, a distância da borda, o arredondamento dos cantos, a cor e a opacidade do vidro, os rótulos, os indicadores e o divisor.
  Solte um aplicativo sobre o centro de um aplicativo fixado ou de uma pilha de apps para agrupá-lo. Role sobre a pilha para trocar o aplicativo da frente, clique para abri-lo ou use o botão do meio para ver todos os aplicativos da pilha.
- **Alterar Ícone…**: clique com o botão direito em um aplicativo no Dock ou no Launchpad para usar seu próprio arquivo PNG/ICO (e restaurar o ícone original).
- Animação de minimização **Genie**, desenhada pelo compositor, com bordas suaves durante todo o percurso até o Dock.
- **Finder** (gerenciador de arquivos), **Spotlight**, **Central de Controle**, **Central de Notificações**, **Mission Control**, **Launchpad / Aplicativos**, **Quick Look**, **Stage Manager** e **Cantos Ativos**.
- **Spotlight** pesquisa aplicativos, arquivos, pastas e conteúdo na Web, realiza cálculos e completa a melhor correspondência enquanto você digita, com os modos Aplicativos, Arquivos, Ações e Área de Transferência. Novidade: também encontra **configurações e ferramentas do Windows** ("gerenciador de dispositivos", "adicionar ou remover programas", serviços, tela, Wi-Fi e cerca de 200 tarefas do Painel de Controle), cada uma com seu próprio ícone.
- **Barras de título do Mac** (botões de fechar, minimizar e maximizar, cantos arredondados e sombras) nas janelas de outros aplicativos, incluindo aplicativos GTK como o GIMP 3. Chrome, Discord, Spotify e outros aplicativos Chromium/Electron mantêm sua própria barra, mas recebem cantos arredondados e uma borda no estilo Mac que combina com a aparência clara ou escura do próprio aplicativo.
- **Botões do Mac no Chrome, Discord e outros aplicativos Electron** (novidade, **experimental**, desativado por padrão): os botões coloridos são colocados na própria barra de título do aplicativo, substituindo os botões do Windows. Ative em Ajustes do Sistema > Mesa e Dock > "Botões do Mac em aplicativos com barra de título própria". Comentários são bem-vindos nas issues.
- **Alertas do macOS** no lugar das caixas de mensagem do Windows e painel Abrir/Salvar do Mac por meio do Finder.
- **Aplicativos integrados**: Ajustes do Sistema, Monitor de Atividade (com pressão de memória), Terminal, Calculadora, Notas, Lembretes, Calendário, TextEdit, Pré-Visualização, Fotos, Música, QuickTime Player, Relógio, Clima, Contatos, Time Machine, Captura de Tela e Forçar Encerramento.
- **Siri com IA** (novo): faça perguntas digitando ou por voz, pelo Spotlight, pela barra de menus ou usando Win+S. Utiliza o serviço de IA que você escolher com sua própria chave, um modelo executado no seu PC ou um aplicativo de IA que você já possui. Consulte [Siri com IA](#siri-com-ia).
- **Gerenciamento de memória como no macOS**: pressão de memória, App Nap e memória recuperável.
- **Temas**: macOS 27 Golden Gate, macOS Tahoe, macOS Sequoia e Mac OS X Leopard.
- **Dynamic Island** (opcional, Ajustes do Sistema > Central de Controle): música, temporizadores, notificações e volume em uma cápsula ou em um **recorte** na parte superior da tela, além de um **histórico da área de transferência** com suas últimas 20 cópias (textos e arquivos), mantido entre reinicializações e criptografado para seu usuário do Windows.
- **Jogos** no Launchpad e no Spotlight reúne os jogos instalados. Os clientes das lojas ficam em **Inicializadores de jogos**.
- **Modo de Jogo** como no macOS: quando um jogo fica em primeiro plano, o WacOS desativa os recursos que mais consomem recursos (vidro real, efeitos do mouse, Cantos Ativos e indexação de arquivos) até que o jogo seja encerrado. Inicializadores de jogos (Riot Client, EA app, Ubisoft Connect, Battle.net e outros) não são considerados jogos. Ajustes do Sistema > Energia.
- **Launchpad**: oculte qualquer aplicativo (clique com o botão direito > Ocultar do Launchpad) ou todas as ferramentas de sistema do Windows de uma só vez.
- **Estilos de ícones** (Padrão, Escuro, Transparente e Colorido), cores de destaque e aparência clara e escura.
- **Personalização da área de trabalho** (tamanho dos ícones, espaçamento da grade, tamanho do texto e widgets), **notificações** (duração dos banners e widgets da Central de Notificações) e **barra de menus** (exibi-la em todos os monitores ou somente no principal).
- **Calendário** com feriados do seu país e início da semana na segunda-feira ou no domingo, **Clima** com qualquer cidade como localização e **Relógio** com cidades personalizadas e alarmes.
- **12 idiomas**: inglês (padrão), português, espanhol, francês, alemão, italiano, japonês, chinês, coreano, russo, polonês e turco (Ajustes do Sistema > Geral > Idioma). As datas também seguem o idioma selecionado.

## Siri com IA

Novidade no WacOS: **Siri** que realmente responde, com tecnologia de IA escolhida por você. A resposta aparece em um painel de vidro na parte superior da tela, palavra por palavra, enquanto o brilho do Apple Intelligence percorre sua borda durante o processamento.

<p align="center"><img src="docs/screenshots/siri-demo.gif" alt="Siri respondendo a uma pergunta no WacOS" width="600"></p>

- **Pergunte de qualquer lugar:** pressione **Win+S**, clique no ícone da Siri na barra de menus ou digite uma pergunta no Spotlight e selecione **Perguntar à Siri**. Comece a digitar depois de uma resposta para fazer a próxima pergunta.
- **Converse com ela:** clique no microfone e fale. A transcrição utiliza o próprio reconhecimento de fala do Windows, no idioma do WacOS.
- **Sua IA, sua chave:** Google Gemini, OpenAI, Anthropic Claude, Groq, OpenRouter, Mistral, DeepSeek ou xAI Grok com sua própria chave de API. A lista de modelos vem do serviço, portanto novos modelos aparecem ao selecionar **Atualizar**.
- **Totalmente local, se preferir:** Ollama ou LM Studio executando um modelo no seu PC, sem que nada saia dele.
- **Sem precisar de chave:** utilize o aplicativo Codex ou Claude Code no qual você já está conectado no seu PC.
- **Pesquise na Web** com o Gemini para perguntas sobre acontecimentos atuais.
- **Ferramentas de Escrita no Notas** utilizam a mesma IA para revisar, reescrever ou resumir seu texto, extrair pontos importantes ou transformá-lo em uma lista ou tabela.

**Privacidade:** o WacOS não possui servidor próprio. Sua pergunta vai diretamente do seu PC para o serviço escolhido (ou permanece no seu PC ao utilizar um modelo local). Sua chave é criptografada pelo Windows (DPAPI), exclusivamente para seu usuário, e nunca é gravada no arquivo de configurações ou no log.

Ative em **Ajustes do Sistema > Apple Intelligence e Siri**: escolha um serviço, cole sua chave e selecione um modelo. Gemini e Groq possuem planos gratuitos suficientes para começar.

## Instalação

1. Baixe `WacOS-Unica.zip` ou `WacOS-<data>.zip` na [página de lançamentos do fork](https://github.com/SilyNoMeta/WacOS/releases).
   Também é possível gerar o pacote localmente seguindo as instruções de [Compilação](#compilação).
2. Extraia-o em qualquer local e abra **`WacOSSetup.exe`**: um único aplicativo que instala, atualiza, modifica e desinstala o WacOS, no estilo do Instalador do macOS.

Os pacotes completos podem incluir estas fontes, sons e cursores do computador usado para o empacotamento.
Esses recursos pertencem a seus respectivos proprietários e seguem suas próprias licenças (consulte [Licença](#licença)):

- **SF Pro e SF Mono**, fontes da Apple (pasta `fontes`; aplica-se a [licença da Apple](https://developer.apple.com/fonts/)). A instalação é opcional.
- **Sons de alerta e interface do macOS**, da Apple (pasta `sons`). Eles são copiados junto com o WacOS.
- **Cursor do macOS Tahoe**, de [jimmyxd2 no DeviantArt](https://www.deviantart.com/jimmyxd2/art/1208233550) (pasta `cursor`). Opcional e oferecido somente com a versão completa do WacOS.
- **Cursor do Mac OS X**, de um pacote de RaZcaL inSIDe que atribui à Apple a provável autoria original (pasta `cursor-leopard`). Ele é copiado junto com o WacOS e utilizado pelo tema Leopard.

Se as fontes, os sons de alerta ou o cursor Tahoe estiverem ausentes (por exemplo, em um pacote compilado por você), o antigo `instalar.cmd` poderá oferecer a opção de obtê-los: as fontes da Apple (extraídas com 7-Zip e instaladas pelo `winget`, se necessário), 14 sons de alerta de [extratone/macOSsystemsounds](https://github.com/extratone/macOSsystemsounds) e o cursor em sua página do DeviantArt, que você deverá baixar manualmente.

O WacOS é instalado somente para seu usuário (sem exigir privilégios de administrador) em `%LOCALAPPDATA%\Programs\WacOS`. Tudo o que ele modifica é registrado em `instalacao.log` nesse diretório. Para desinstalar, utilize **Configurações > Aplicativos > Aplicativos instalados > WacOS > Desinstalar** (ou abra `WacOSSetup.exe` novamente). Os antigos scripts `instalar.cmd` / `desinstalar.cmd` continuam no pacote para uso avançado.

- Encerrar o WacOS: `Ctrl+Alt+Shift+F12`. Saída de emergência (restaura o Explorer): `Ctrl+Alt+Shift+F11`.

### Utilize somente os aplicativos ou somente as barras de título

Já possui sua própria configuração? O `WacOSSetup.exe` pergunta o que você deseja instalar:

1. **WacOS completo** (barra de menus, Dock, Finder...).
2. **Somente os aplicativos escolhidos por você** (Finder, Notas, Calculadora, Música, Pré-Visualização...): os atalhos são adicionados a uma pasta **WacOS** no menu Iniciar. Cada aplicativo desenha sua própria barra de título do Mac, com ou sem o shell em execução.
3. **Somente as barras de título do Mac** nos seus outros aplicativos: `WacOSTitleBars.exe`, com opção de inicialização junto com o login. Desative com `WacOSTitleBars.exe --sair` (ele também é encerrado quando o shell completo é iniciado e assume o controle).
4. **Aplicativos + barras de título**.

As opções 2 a 4 mantêm a barra de tarefas do Windows, o Explorer e suas pastas como estão, sem adicionar a tarefa de inicialização do shell. Os temas e o idioma são lidos dos Ajustes do Sistema (instale-o como um dos aplicativos para poder alterá-los).

Os aplicativos que nunca devem receber a barra de título do Mac devem ser adicionados, um por linha, em `%APPDATA%\Shell\janelas-excluidas.txt`.

Os aplicativos integrados mantêm os cantos das janelas desenhados pelo Windows, portanto modificações que alteram o raio dos cantos (como os cantos arredondados do Windhawk) não devem mais deixar uma moldura quadrada ao redor deles.

## Atualizações

Em **Ajustes do Sistema > Geral > Atualização de Software**, o WacOS mostra a versão instalada e procura
pacotes publicados no [SilyNoMeta/WacOS](https://github.com/SilyNoMeta/WacOS/releases) com tags no histórico da
branch `develop` do fork. Quando há um pacote mais recente, **O que falta nesta edição** mostra os commits
pendentes confirmados. **Atualizar Agora** instala o pacote depois de verificar o SHA-256 publicado pelo GitHub
e mantém seus ajustes. Se ainda não houver um pacote instalável publicado no fork, o WacOS informa isso.

A versão do [projeto de origem renzyxx/WacOS](https://github.com/renzyxx/WacOS/releases/latest) aparece em um
painel separado para consulta. A instalação manual e a automática usam os pacotes do fork.

O GitHub Actions verifica se cada commit enviado para `main` é compilado corretamente.

## É seguro?

Uma pergunta justa para qualquer programa que substitui sua barra de tarefas. Você não precisa simplesmente confiar no autor:

- **Código disponível.** Todos os arquivos estão neste repositório: leia-os e compile o projeto você mesmo (consulte [Compilação](#compilação)).
- **Rede.** Sem telemetria e sem contas. Estes são os endereços acessados pelo próprio código do WacOS:
  - `api.open-meteo.com`: previsão do tempo. Recebe as coordenadas das cidades escolhidas por você (até que uma seja selecionada, utiliza uma cidade estimada a partir do fuso horário do Windows). O shell consulta no início e a cada 15 minutos, mesmo com o widget oculto (exceto no modo "Somente Dock e barra de menus"); o aplicativo Clima faz o mesmo enquanto estiver aberto.
  - `geocoding-api.open-meteo.com`: pesquisa de cidades no Clima e no Relógio. Recebe o nome pesquisado e seu idioma.
  - `date.nager.at`: feriados nacionais no Calendário (ativado por padrão; desmarque esse calendário para interromper as consultas). Recebe o ano e o código do país definidos pela região do Windows.
  - `suggestqueries.google.com`: sugestões do Spotlight. Recebe o que você digita no Spotlight e seu idioma, conforme você digita. Ativado por padrão; `spotlight_google=0` em `%APPDATA%\Shell\ajustes.txt` desativa esse recurso.
  - `api.github.com`: consulta as versões do fork e do projeto de origem. O Shell verifica 90 segundos após
    iniciar e a cada 6 horas quando as notificações ou as atualizações automáticas estão ativadas. A página
    Atualização de Software e o `WacOSSetup.exe` também podem consultar o GitHub. A consulta inclui o ID do commit
    instalado para identificar as alterações pendentes.
  - `github.com` e `release-assets.githubusercontent.com`: download do pacote quando você escolhe atualizar.
  - Somente no antigo `instalar.cmd`, para arquivos ausentes do pacote e apenas se você autorizar: `devimages-cdn.apple.com` (fontes), `raw.githubusercontent.com` (sons) e `winget`, que utiliza seus próprios endereços (7-Zip, para extrair as fontes).

  Links, pesquisas na Web e a página do cursor no DeviantArt são abertos no seu navegador. Execute o WacOS com um firewall, como simplewall ou GlassWire, e monitore as conexões por conta própria (a verificação de atualização aparece como `powershell.exe`).
- **O que ele instala.** Uma tarefa agendada para iniciar junto com o login, com permissões normais de usuário. Nenhum serviço, driver ou privilégio de administrador. A desinstalação (Aplicativos instalados > WacOS) remove tudo.
- **Os jogos são preservados.** A DLL da barra de título nunca é carregada em jogos, inicializadores ou programas com sistemas antitrapaça: ela verifica a pasta do programa, os arquivos do mecanismo e do sistema antitrapaça próximos a ele, as classes das janelas do mecanismo e a tela cheia exclusiva. Mesmo que seja carregada, ela se recusa a iniciar dentro de um jogo. Adicione suas próprias exceções em `%APPDATA%\Shell\janelas-excluidas.txt`.
- **Antivírus.** Um shell precisa realizar operações que podem parecer suspeitas para sistemas heurísticos: iniciar junto com o login, utilizar hooks de teclado e mouse para atalhos como a tecla Win e os Cantos Ativos e carregar sua DLL de barra de título em outros aplicativos. O pacote `build-12` apresenta [1/66 no VirusTotal](https://www.virustotal.com/gui/file/310ab4f16824500a8d77225fef66a62e499c32d6d5484a8752b119b7f24e67f3), uma única detecção heurística baseada em IA. Os scripts de instalação são PowerShell puro e podem ser lidos: sem C# embutido, sem janelas ocultas, e o atualizador verifica o SHA-256 do pacote com o valor publicado pelo GitHub. Se o Microsoft Defender sinalizar o programa no seu PC, trata-se de um falso positivo que já foi reportado à Microsoft; por favor, [abra uma issue](https://github.com/renzyxx/WacOS/issues) informando o nome da ameaça.

## Testes e estabilidade

O WacOS é testado no PC do autor após cada alteração, e o [registro de alterações](docs/registro-mudancas.txt) (em português) documenta o que foi modificado, como foi verificado e o que ainda não foi testado. Alguns dos testes:

- **Teste de estresse** (15 a 30 minutos): programas de teste abrem, minimizam e fecham janelas continuamente enquanto o Mission Control e o Launchpad são abertos e fechados. A memória, os handles e os objetos GDI/USER do shell são monitorados. Eles aumentam e diminuem com o Mission Control, em vez de crescer continuamente; os aplicativos de teste com a DLL da barra de título mantêm o consumo estável após mais de 60 ciclos.
- **Watchdog:** o shell reinicia automaticamente se realmente travar. Um falso alarme durante animações intensas (que reiniciava um shell ainda funcional) foi identificado no teste de estresse e corrigido: nenhum reinício nos testes seguintes.
- **Animações quadro a quadro:** a animação Genie e outras animações do compositor são gravadas com Desktop Duplication (uma captura de tela comum não consegue registrá-las) e verificadas quadro a quadro. Foi assim que a animação Genie "pixelada" foi rastreada até as fatias em degraus e corrigida com fatias trapezoidais.
- **Barras de título entre atualizações:** as barras de título são carregadas por meio de um pequeno carregador fixo (`WacOSGancho.dll`), portanto atualizar ou reiniciar o WacOS não consome mais os slots limitados de hooks do Windows; testado substituindo a DLL da barra de título três vezes durante uma única sessão de login.
- **Investigação de travamentos:** uma thread de monitoramento grava a pilha de qualquer bloqueio da interface de 1 segundo ou mais em `shell.log`, e o shell e a DLL da barra de título nunca aguardam o disco, o Registro ou outro processo na thread de uma janela. Em um disco ocupado, isso reduziu congelamentos de vários segundos no shell e em aplicativos como Discord e Chrome para apenas alguns milissegundos.
- **Bugs reportados** no Reddit, GitHub e Discord são reproduzidos sempre que possível (vídeos ajudam bastante!).

Limitações conhecidas: aplicativos executados como administrador não conseguem receber a barra de título do Mac a partir de um shell que não esteja elevado, e a primeira instalação da `build-18` ou posterior exige sair da sessão uma vez para que o novo carregador da barra de título assuma o controle.

## Roteiro

- **Dynamic Island**: mais atividades (inspiradas no [Atoll](https://github.com/Ebullioscopic/Atoll); nenhum código foi copiado).
- **Versões assinadas**, para que as heurísticas de antivírus deixem de sinalizar os scripts do instalador.
- Tem alguma ideia? [Abra uma issue](https://github.com/renzyxx/WacOS/issues).

## Apoie o projeto

O WacOS é gratuito e desenvolvido no meu tempo livre. Se você gosta do projeto, um café ajuda bastante e mantém as atualizações chegando ☕

<a href="https://buymeacoffee.com/renzyx"><img src="https://cdn.buymeacoffee.com/buttons/v2/default-yellow.png" alt="Buy Me a Coffee" height="50"></a>

Adicionar uma estrela ao repositório e compartilhar o projeto também ajuda.

## Compilação

Desde a build-63 o WacOS é escrito em **Rust** (a edição antiga em C++, em `src/`, está congelada, tag `cpp-final`).
Precisa do [Rust](https://rustup.rs) (stable, com o alvo `i686-pc-windows-msvc` para a DLL de 32 bits das barras de
título), do Visual Studio 2022 Build Tools (linker MSVC) e do Windows 10/11 SDK (`rc.exe` para ícones e versão).

```
rustup target add i686-pc-windows-msvc
powershell -File rust-teste\build-rust.ps1 -Unica     tudo, saída em rust-teste\dist\WacOS-Unica\bin
cd rust-teste && cargo build -p wacos-shell            conferir um pacote só (shell, finder, ajustes...)
tools\empacotar.ps1 -Bin rust-teste\dist\WacOS-Unica\bin   o pacote de instalação (dist\WacOS-<data>.zip)
```

### Publicar um pacote do fork

Compile o commit que receberá a tag com o mesmo identificador de versão:

```powershell
powershell -File rust-teste\build-rust.ps1 -Unica -Versao develop-2026-12-03 -Zip
```

Anexe `rust-teste/dist/WacOS-Unica.zip` a um lançamento publicado no [fork SilyNoMeta/WacOS](https://github.com/SilyNoMeta/WacOS/releases)
com a mesma tag. A tag começa com uma letra ou um número e pode conter letras, números, pontos, sublinhados e
hífens. O pacote criado com `tools/empacotar.ps1` a partir da mesma compilação também é aceito com o nome
`WacOS-AAAA-MM-DD.zip`.

O script `tools/publicar.ps1` pertence ao fluxo de publicação do projeto de origem. Para publicar no fork,
siga os passos acima.

## Estrutura

Todo o código fica em `rust-teste/` (um workspace do Cargo):

- `shell`: o shell (barra de menus, Dock, Spotlight, Central de Controle, Mission Control, Ilha Dinâmica, Liquid Glass...).
- `apps/*`: Finder, Ajustes do Sistema (`ajustes`), Monitor de Atividade (`monitor`) e os outros apps.
- `janelas`: barras de título do Mac nas janelas dos outros apps; `dialogo`: os painéis Abrir/Salvar e alertas do Mac.
- `comum`: código compartilhado (nomes, idiomas em `comum/idioma`, vidro, sombras, ajustes).
- `instalador`: scripts de instalar, atualizar e desinstalar. `tools`: ferramentas de compilação e pacote.
- `icones`: pacotes de ícones (Sequoia, Tahoe) e SF Symbols.
- `src/`: a edição antiga em C++, só para consulta. Pull requests nela não são mais aceitos.

## Desempenho

Medido no PC do autor (i9-14900K, RTX 3070 Ti, 3440×1440 a 174 Hz). Em repouso, o shell utiliza cerca de 1% de um núcleo da CPU e nenhum tempo de GPU; com um jogo em primeiro plano (Modo de Jogo ativado), cerca de 2% de um núcleo e nenhum tempo de GPU. Memória: cerca de 350 a 500 MB para o shell (a maior parte corresponde ao índice de arquivos do Spotlight), além de aproximadamente 100 MB para o Finder oculto, que permite abrir janelas do Finder instantaneamente. As animações são executadas de acordo com o ciclo de atualização do monitor, não por temporizadores, e nada fica sendo consultado enquanto o sistema está ocioso. Minimizar uma janela exige cerca de 55 ms de preparação (captura da janela, níveis de detalhe e aproximadamente 400 fatias animadas) antes do início da animação Genie; o restante é executado pela GPU no compositor do Windows.

Em notebooks com duas GPUs, configure `WacOSShell.exe` como **Alto desempenho** em Configurações do Windows > Sistema > Tela > Gráficos. Se as animações ainda apresentarem travamentos, Ajustes do Sistema > Aparência > Transparência e Efeitos > **Reduzir transparência** desativa o desfoque do Liquid Glass, o efeito mais pesado.

## Contribuindo

Pull requests são bem-vindos, mas a lista de contribuidores é para quem realmente constrói o WacOS: você aparece como
contribuidor a partir de **pelo menos 10 commits aceitos com alterações significativas** (recursos, correções de bugs,
portes). Mudanças pequenas e pontuais (erro de digitação, um texto, um ajuste no README) podem entrar num commit meu,
sem crédito de coautor. Veja o [CONTRIBUTING.md](CONTRIBUTING.md).

## Licença

**Tela de bloqueio do Mac (experimental, `tools\authux`):** feita sobre o [AuthUX](https://github.com/world-windows-federation/AuthUX),
da World Windows Federation e seus contribuidores (wiktorwiktor12, Amrsatrio, rounk-ctrl, AM_Erizur, aubymori,
CatmanFan, LuisYeah1234-hub, Isabella Lulamoon, __haeppy), que por sua vez se baseia na decompilação do
[ConsoleLogon](https://github.com/world-windows-federation/ConsoleLogon). É um programa à parte, sob **GPL-3.0**, fora
da licença do WacOS; o código-fonte dele (com as mudanças no estilo do Mac) vai anexado a cada versão que o inclui.
Obrigado a todos que tornaram isso possível.

**O WacOS disponibiliza seu código-fonte, mas não é um projeto de código aberto.** Copyright (c) 2026 renzyxx, todos os direitos reservados.

Consulte [LICENSE](LICENSE) para conhecer os termos completos.

- ✅ Você pode ler o código, compilá-lo e executar o WacOS nos seus próprios PCs para uso pessoal, além de enviar pull requests.
- ❌ Você não pode copiar o código (ou partes dele) para outro projeto, redistribuir o WacOS (reuploads, espelhos, repacotamentos ou versões modificadas) nem utilizá-lo comercialmente sem autorização por escrito.

Deseja utilizar algo do WacOS em seu próprio projeto ou fazer uma adaptação? Abra uma issue e peça autorização primeiro.

Os ícones, fontes, sons e papéis de parede da Apple, assim como os pacotes de ícones e cursores de terceiros incluídos no pacote de lançamento, não estão cobertos pela licença: eles pertencem aos seus respectivos proprietários e são incluídos somente para uso pessoal. Um mod do Windhawk em `docs/windhawk/bloqueio-sequoia/` é derivado de código GPL-3.0 e mantém essa licença.

## Observação

Apple, macOS, Finder e nomes e ícones relacionados pertencem à Apple Inc. Este é um projeto pessoal e não comercial, sem afiliação com a Apple. Os ícones, fontes e sons incluídos são destinados somente ao uso pessoal.
