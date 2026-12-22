# Servern

Servern talar om för hosten, headsetet och klienten var de andra finns, så att de kan ansluta
direkt till varandra från olika nätverk. Bild, ljud, mus och tangentbord går aldrig genom den, och
när två enheter är anslutna behövs den inte förrän de ska hitta varandra igen.

## Det här behövs

- En dator med Ubuntu och [Docker](https://docs.docker.com/engine/install/ubuntu/) som alltid är på,
  till exempel en VPS. Bygget behöver ungefär 1,5 GB ledigt minne och 3 GB ledig disk.
- En publik IP-adress som inte ändras. Ett domännamn går också, men behövs inte. Står servern hemma
  går det med ett domännamn som följer din IP-adress (dynamisk DNS).

## 1. Öppna porten

Servern använder bara port **7842**, för både **UDP och TCP**. Den behöver öppnas på två ställen:

- **Hos den som hyr ut din VPS.** Leta efter "Firewall" eller "Security group" på deras webbplats.
  Lägg till två regler för inkommande trafik från alla adresser: UDP 7842 och TCP 7842. Saknas en
  sådan sida finns det oftast ingen brandvägg där.
- **I Ubuntu**, om `sudo ufw status` svarar `active`:

  ```sh
  sudo ufw allow 7842
  ```

  Det gäller både UDP och TCP. Använder du en annan brandvägg än ufw öppnar du porten i den.

Står servern hemma ska routern i stället skicka porten vidare till den.

## 2. Starta

Byt `203.0.113.10` mot din VPS:s publika IP-adress:

```sh
git clone https://github.com/spelmastaren/VRComputer-use.git
cd VRComputer-use/server
echo "VRCU_ADDRESS=203.0.113.10" > .env
sudo docker compose up -d --build            # tar några minuter första gången
sudo docker compose logs                     # ska visa "Ready at ..."
```

Avbryts bygget med `signal: 9` räckte minnet inte till. Lägg till växlingsminne och försök igen:

```sh
sudo fallocate -l 2G /swapfile && sudo chmod 600 /swapfile
sudo mkswap /swapfile && sudo swapon /swapfile
```

## 3. Kontrollera utifrån

Kör det här i PowerShell på din Windowsdator, med din adress:

```powershell
Test-NetConnection 203.0.113.10 -Port 7842
```

`TcpTestSucceeded : True` betyder att TCP är öppen. UDP går inte att kontrollera så. Om hosten inte
får kontakt trots att TCP fungerar är det oftast UDP-regeln som saknas.

## 4. Koppla hosten

Hämta sedan installationskoden och klistra in den i hostprogrammet:

```sh
sudo docker compose exec vrcu-server cat /data/setup-code
```

Koden är hemlig, för den som har den kan registrera en egen host på servern. Den ger inte tillgång
till din dator. Headsetet och klienten behöver den inte. De får bara adressen och en tillfällig kod
på 10 siffror som hosten visar när du parar dem.

## Sköta om

| Vad | Hur |
|---|---|
| Uppdatera | `git pull && sudo docker compose up -d --build` |
| Byta adress | Ändra `.env`, kör `sudo docker compose up -d` och ge hosten den nya koden. Parade enheter får adressen av hosten nästa gång de ansluter. |
| Säkerhetskopiera | Volymen `data`. Försvinner den får servern en ny nyckel, och hosten behöver en ny kod. |
| Ny hemlighet | `sudo docker compose exec vrcu-server rm /data/secret`, starta om och ge hosten den nya koden. |

Servern sparar inga listor över enheter och skriver inga koder i loggen. Den loggar hostens adress
när hosten ansluter.
