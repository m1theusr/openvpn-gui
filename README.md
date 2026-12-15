# OpenVPN GUI

Cliente OpenVPN gráfico para Linux (GNOME) desenvolvido em Rust com GTK4 e Libadwaita.

![Rust](https://img.shields.io/badge/Rust-1.92+-orange?logo=rust)
![GTK4](https://img.shields.io/badge/GTK4-4.14+-blue?logo=gnome)
![License](https://img.shields.io/badge/License-GPL--3.0-green)

## Sobre

O **OpenVPN GUI** troca o `sudo openvpn --config ~/Downloads/perfil.ovpn` no terminal por uma interface no estilo do OpenVPN Connect para Windows: você importa o `.ovpn` uma vez e depois conecta e desconecta com um clique.

## Funcionalidades

- **Importação sem atrito**: arraste o `.ovpn` para a janela, use *Browse Files…* (já abre em Downloads) ou abra o arquivo direto pelo gerenciador de arquivos. Os `.ovpn` novos na pasta Downloads aparecem sozinhos na tela inicial, com botão de importar.
- **Revisão antes de importar**: mostra servidor e protocolo, se o perfil pede usuário e senha, e avisa sobre arquivos referenciados que faltam ou sobre scripts que rodariam como root (`up`, `down`, …).
- **Conexão com um clique**: o toggle por perfil só fica verde quando o túnel está de fato estabelecido. O card de status mostra as etapas ("Resolvendo servidor…", "Autenticando…").
- **Autenticação completa**: usuário e senha, OTP (*static challenge*), *challenge/response* dinâmico, passphrase de chave privada e **login SSO pelo navegador** (`IV_SSO openurl` / `WEB_AUTH`). Se a senha estiver errada, o app pede de novo sem derrubar a conexão.
- **Senhas no chaveiro do sistema** (GNOME Keyring/KWallet via Secret Service), nunca em texto puro.
- **Monitoramento ao vivo**: gráfico de download e upload, velocidade, bytes transferidos, IP da VPN, servidor e tempo conectado.
- **Log da conexão** por perfil, com botão de copiar, para diagnosticar falhas.
- **Várias conexões simultâneas**, bandeja do sistema com conectar/desconectar pelo menu, e notificações.
- **Conexões sobrevivem ao app**: com *Disconnect on Quit* desligado, os túneis continuam ativos e são retomados quando o app reabre.
- **Design fluido**: layout adaptativo (status e tráfego lado a lado em janelas largas), animações de estado, tema claro e escuro.

## Como usar

1. Baixe o `.ovpn` do portal da sua VPN para a pasta **Downloads**.
2. Abra o OpenVPN GUI. O arquivo aparece em **Found in Downloads**; clique em **Import**.
3. Revise o perfil e clique em **Add and Connect**.
4. Informe a senha de administrador quando o sistema pedir (é o mesmo papel do `sudo`).

Clique em um perfil para renomear, ajustar a autenticação, ver o log ou remover.

## Dependências

### Runtime

- `gtk4` >= 4.14
- `libadwaita-1` >= 1.5
- `openvpn` (CLI, 2.5+)
- `polkit` (`pkexec`) e um agente de autenticação (o GNOME já inclui)
- Secret Service (GNOME Keyring ou KWallet) para lembrar senhas
- Opcional: bandeja do sistema (StatusNotifierItem). No GNOME, instale a extensão **AppIndicator**.

### Build

- `rust` >= 1.92 e `cargo`
- `pkg-config`
- `gtk4-devel` / `libgtk-4-dev`
- `libadwaita-devel` / `libadwaita-1-dev`

## Compilação

```bash
# Fedora/Nobara
sudo dnf install gtk4-devel libadwaita-devel rust cargo pkg-config openvpn

# Ubuntu/Debian
sudo apt install libgtk-4-dev libadwaita-1-dev rustc cargo pkg-config openvpn

cargo build --release
./target/release/openvpn-gui
```

### Pedir a senha de admin só uma vez (opcional)

Os pacotes `.deb` e `.rpm` instalam uma política polkit que mantém a autorização por alguns minutos, e **só para este app**. Assim, reconectar ou trocar de perfil não pede a senha de novo. Para usar a política com um build local:

```bash
sudo install -m644 data/com.github.m1theusr.OpenVPNGUI.policy /usr/share/polkit-1/actions/
```

## Testes

```bash
cargo test                       # testes unitários
cargo test -- --include-ignored  # + integração com o binário openvpn (sem root)
```

## Estrutura do Projeto

```
src/
├── main.rs             # Entry point
├── app.rs              # Ciclo de vida, ações, atalhos, notificações, bandeja
├── core.rs             # Estado compartilhado: perfis + VPN + chaveiro + preferências
├── config.rs           # Constantes e diretórios (config, runtime, Downloads)
├── settings.rs         # Preferências (settings.json)
├── secrets.rs          # Senhas no Secret Service (oo7)
├── format.rs           # Formatação de bytes, velocidade e duração
├── tray.rs             # Bandeja do sistema (ksni)
├── profile/
│   ├── ovpn.rs         # Parser de .ovpn (servidor, auth, arquivos, scripts)
│   ├── model.rs        # Modelo Profile
│   ├── store.rs        # Persistência, importação e migração
│   └── discovery.rs    # Busca de .ovpn em Downloads
├── vpn/
│   ├── mgmt.rs         # Protocolo da management interface do OpenVPN
│   ├── session.rs      # Uma conexão: pkexec + socket de controle (thread)
│   └── service.rs      # Estado das conexões, tráfego, credenciais (thread da UI)
└── ui/
    ├── window.rs       # Janela principal e dashboard
    ├── import.rs       # Telas de importação e revisão
    ├── profile_page.rs # Detalhes do perfil e log
    ├── profile_row.rs  # Linha de perfil com toggle
    ├── status_ring.rs  # Anel de status animado
    ├── graph.rs        # Gráfico de tráfego
    ├── dialogs.rs      # Credenciais e confirmações
    ├── preferences.rs  # Preferências
    └── widgets.rs      # Componentes base
data/
├── resources/style.css # Design system (tokens e componentes)
├── *.desktop           # Atalho + associação com arquivos .ovpn
└── *.policy            # Política polkit
```

## Como funciona

Cada conexão roda `pkexec openvpn --daemon` com a **management interface** do OpenVPN num socket Unix privado (`$XDG_RUNTIME_DIR/openvpn-gui/<perfil>.sock`), acessível só pelo seu usuário (`--management-client-user`). O app recebe estado, tráfego, logs e pedidos de senha em tempo real pelo socket, e responde por ele. Nenhuma senha é gravada em disco.

## Armazenamento

| O quê | Onde |
|---|---|
| Perfis | `~/.config/openvpn-gui/profiles.json` |
| Cópias privadas dos `.ovpn` (permissão 0600) | `~/.config/openvpn-gui/profiles/<id>/` |
| Preferências | `~/.config/openvpn-gui/settings.json` |
| Senhas | Chaveiro do sistema (Secret Service) |
| Sockets de controle | `$XDG_RUNTIME_DIR/openvpn-gui/` |

Perfis de versões anteriores (≤ 0.4) são migrados automaticamente: as senhas salvas em texto puro vão para o chaveiro e saem do `profiles.json`.

## Licença

Este projeto é licenciado sob a [GPL-3.0](LICENSE).

## Autor

Desenvolvido por [m1theusr](https://github.com/m1theusr).
