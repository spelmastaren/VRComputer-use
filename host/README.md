# Värdappen

Körs på speldatorn (Windows 11). Den strömmar alla skärmar genom
[Sunshine](https://github.com/LizardByte/Sunshine/releases) och tar emot mus och
tangentbord från VR-appen eller en klientdator. Hur delarna pratar med varandra
står i [docs/protocol.md](../docs/protocol.md).

## Installera

1. Installera Sunshine. Du behöver inte ställa in något i det.
2. Öppna en terminal som administratör i mappen med `vrcu-host.exe` och kör
   `.\vrcu-host.exe install`. Då startar värden med Windows och fungerar även på
   inloggningsskärmen. Windows slutar också reagera på korta tryck på
   strömknappen, så att SwitchBot inte kan stänga av datorn av misstag. Lägg till
   `--keep-power-button` om du inte vill det.
3. Starta `C:\Program Files\VRComputerUse\vrcu-host-ui.exe` och välj
   **Parkoppla en ny enhet**.

För att nå datorn från andra nätverk behöver du vår server, se `server/`. Klistra
in dess installationskod i fönstret, eller kör
`.\vrcu-host.exe server <sökväg till setup-code>`. Gör det före parkopplingen. Utan
server fungerar allt på samma nätverk.

Servern hjälper bara enheterna att hitta varandra. Bild, ljud, mus och tangentbord
går alltid direkt mellan dem. Om ett nätverk hindrar det kan du öppna UDP-port 47801
till speldatorn i routern.

`.\vrcu-host.exe uninstall` tar bort tjänsten och återställer strömknappen, men
behåller parkopplingarna.

## Utveckla

- `cargo run -p vrcu-host -- run --mock` låtsas ha två skärmar och skriver ut den
  indata som kommer in. Det fungerar på Linux och kräver inte Sunshine.
- `cargo run -p vrcu-host -- pair` visar en parkopplingskod.
- `cargo test -p vrcu-host` kör testerna.
- `cargo build -p vrcu-host --release --target x86_64-pc-windows-gnu` bygger för
  Windows från Linux och kräver `mingw-w64`.
- `--listen 0.0.0.0:47800` tar även emot enheter som ansluter utan `shared/link`.
  Använd det bara under utveckling.

## Så fungerar det

- Enheter når värden genom en krypterad direktanslutning ([shared/link](../shared/link)).
  Den släpper bara in parkopplade enheter, och bara till styrkanalen och videon.
  Varken värden eller Sunshine går att nå direkt från nätverket.
- Sunshine strömmar en skärm i taget. Därför startar värden ett Sunshine per
  skärm, med egen port från 48100 och uppåt, så att ett annat Sunshine kan köras
  samtidigt.
- Sunshine berättar bara i sin logg vad det kallar skärmarna. En ny skärm gör
  därför att värden först startar Sunshine en kort stund för att läsa loggen.
- Tjänsten startar värden med systemrättigheter i den session som syns på
  skärmen. Utan det går det inte att se eller styra inloggningsskärmen.

## Begränsningar

- Spel med strängt fuskskydd kan ignorera mus och tangentbord som skickas av ett
  program.
