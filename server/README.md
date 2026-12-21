# Servern

Servern talar om för hosten, headsetet och klienten var de andra finns, så att de kan ansluta
direkt till varandra från olika nätverk. Bild, ljud, mus och tangentbord går aldrig genom den, och
när två enheter är anslutna behövs den inte förrän de ska hitta varandra igen.

## Det här behövs

- En dator med Ubuntu och [Docker](https://docs.docker.com/engine/install/ubuntu/) som alltid är på.
- En adress som inte ändras: ett domännamn eller en fast publik IP-adress. En hyrd server passar
  bäst. Hemma går det med ett domännamn som följer din IP-adress (dynamisk DNS).
- Port **7842** öppen för både **UDP och TCP**, i serverns brandvägg och hos den som hyr ut den.
  Står servern hemma ska routern också skicka porten vidare till den.

## Starta

```sh
git clone https://github.com/spelmastaren/VRComputer-use.git
cd VRComputer-use/server
echo "VRCU_ADDRESS=vr.example.se" > .env     # din adress
docker compose up -d --build
sudo ufw allow 7842                          # om du använder ufw
docker compose logs                          # ska visa "Ready at ..."
```

Hämta sedan installationskoden och klistra in den i hostprogrammet:

```sh
docker compose exec vrcu-server cat /data/setup-code
```

Koden är hemlig, för den som har den kan registrera en egen host på servern. Den ger inte tillgång
till din dator. Headsetet och klienten behöver den inte. De får bara adressen och en tillfällig kod
på 10 siffror som hosten visar när du parar dem.

## Sköta om

| Vad | Hur |
|---|---|
| Uppdatera | `git pull && docker compose up -d --build` |
| Byta adress | Ändra `.env`, kör `docker compose up -d` och ge hosten den nya koden. Parade enheter får adressen av hosten nästa gång de ansluter. |
| Säkerhetskopiera | Volymen `data`. Försvinner den får servern en ny nyckel, och hosten behöver en ny kod. |
| Ny hemlighet | `docker compose exec vrcu-server rm /data/secret`, starta om och ge hosten den nya koden. |

Servern sparar inga listor över enheter och skriver inga koder i loggen. Den loggar hostens adress
när hosten ansluter.
