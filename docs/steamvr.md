# SteamVR i headsetet

Du går in i SteamVR från VR-appen med knappen **SteamVR**. Det fungerar hemma och från andra
nätverk. Själva VR-bilden visas av [ALVR](https://github.com/alvr-org/ALVR), som är gratis och har
öppen källkod. All trafik går direkt mellan headsetet och datorn genom vår egen krypterade
anslutning.

> **Inte provat på riktig utrustning ännu.** Anslutningen är testad mellan simulerade nätverk, och
> inställningarna är kontrollerade mot ALVR:s egen kod. SteamVR, ALVR och Quest har inte körts
> tillsammans. Se listan längst ner.

## Förbered en gång

På datorn:

1. Installera Steam och SteamVR, och starta SteamVR en gång.
2. Ladda ner **ALVR 20.14.1** (`alvr_streamer_windows.zip`) från
   [ALVR:s sida på GitHub](https://github.com/alvr-org/ALVR/releases/tag/v20.14.1). Packa upp den i
   en mapp som får ligga kvar.
3. Starta `ALVR Dashboard.exe`, gå igenom guiden och tryck på **Launch SteamVR**. Då känner SteamVR
   till ALVR. Du behöver inte lägga till headsetet där.
4. Starta PowerShell som administratör i mappen `scripts` och kör
   `powershell -ExecutionPolicy Bypass -File steamvr.ps1 -ProtectAlvr`. Annars kan alla på ditt
   nätverk ändra ALVR:s inställningar, för den sidan har inget lösenord.

I headsetet: installera [ALVR från Metas butik](https://www.meta.com/experiences/alvr/7674846229245715/).
Versionen måste börja med samma siffror som på datorn, alltså 20.14. Om butiken har en annan
version installerar du `alvr_client_android.apk` från samma sida på GitHub som ovan. Starta ALVR en
gång och godkänn det den frågar om.

## Använd

1. Öppna VR-appen och anslut till datorn som vanligt.
2. Tryck på **SteamVR**. Datorn startar SteamVR, och sedan öppnas ALVR. Första gången kan SteamVR
   starta om av sig självt.
3. Gå tillbaka genom att öppna VR-appen igen. Skärmarna kommer tillbaka.

VR-appen måste ligga kvar i bakgrunden, för den håller anslutningen uppe.

## Om det inte fungerar

| Det du ser | Gör så här |
|---|---|
| `steam_missing` eller `steamvr_missing` | Installera programmet och starta det en gång. |
| `alvr_missing` | Gör steg 3 ovan. Flytta inte ALVR-mappen efteråt. |
| `alvr_no_answer` | Titta på datorns skärm. SteamVR kan visa en fråga eller ha stängt av ALVR efter en krasch (Inställningar, Start, Hantera tillägg). |
| `alvr_refused` | Fel version av ALVR på datorn. Använd 20.14.1. |
| ALVR i headsetet väntar på anslutning | Kontrollera att versionerna stämmer och att VR-appen är ansluten. |
| Hackig bild utanför hemmet | Sänk bithastigheten i ALVR Dashboard. Den ska vara klart lägre än uppladdningshastigheten där datorn står. |

## Varför ALVR

| | Olika nätverk | Kostnad | Anmärkning |
|---|---|---|---|
| **ALVR** | Ja, genom vår anslutning | Gratis | Går att ställa in från vårt program |
| Steam Link i Quest | Nej, bara [samma nätverk](https://steamcommunity.com/app/353380/discussions/11/4038102936191217565/) | Gratis | Enklast om du bara spelar hemma |
| Virtual Desktop | Egen lösning, som inte går genom vår anslutning | Kostar | Inte undersökt närmare |

## Så fungerar det

ALVR på datorn ansluter till headsetet på TCP-port 9943 (styrning) och 9944 (bild, ljud och
rörelser). Hostprogrammet har de portarna på `127.0.0.2` och för dem vidare till headsetet.
`scripts/steamvr.ps1` startar SteamVR, lägger in headsetet med adressen `127.0.0.2` och väljer TCP
för bilden. ALVR:s UDP-läge går inte att använda, för ALVR och vår anslutning skulle då behöva
samma port i headsetet. TCP kan ge korta hack när paket försvinner på vägen.

## Prova på riktig utrustning

1. Hemma: gör stegen ovan och tryck på SteamVR. SteamVR Home ska synas inom två minuter, och
   huvud- och handrörelser ska följa med.
2. Spela i tio minuter och läs av fördröjningen i ALVR Dashboard.
3. Koppla headsetet till mobilens surfzon och gör om steg 1 och 2.
4. Byt från surfzonen till wifi mitt i. Bilden ska komma tillbaka av sig själv.
5. Gå tillbaka till VR-appen. Skärmarna ska synas, och mus och tangentbord ska fungera.
