//! Périphérique Bluetooth LE pour Windows (serveur GATT).
//!
//! Le PC publie un service avec deux caractéristiques :
//! - `rx` : le téléphone (central) y écrit des octets (écriture avec réponse) ;
//! - `tx` : le PC y envoie des octets par notification au téléphone abonné.
//!
//! C'est un simple tuyau d'octets : découpage en morceaux, chiffrement et
//! protocole sont à la charge de l'appelant. Le téléphone peut se connecter
//! sans appairage Windows (protection « Plain »).

use std::sync::{Arc, Mutex};

use windows::Devices::Bluetooth::BluetoothAdapter;
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristicProperties, GattLocalCharacteristic, GattLocalCharacteristicParameters,
    GattProtectionLevel, GattServiceProvider, GattServiceProviderAdvertisementStatusChangedEventArgs,
    GattServiceProviderAdvertisingParameters, GattSubscribedClient, GattWriteOption,
    GattWriteRequestedEventArgs,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};
use windows_core::{IInspectable, GUID, HSTRING};

/// Ce qui arrive côté PC.
#[derive(Debug)]
pub enum Event {
    /// État de la publicité (Started, Aborted, StartedWithoutAllAdvertisementData…).
    Advertising(String),
    /// Un central s'est abonné aux notifications ; `max` = taille max d'une notification.
    Subscribed { client: String, max: u16 },
    /// Un central s'est désabonné (ou est parti hors de portée).
    Unsubscribed { client: String },
    /// Octets écrits par un central.
    Data { client: String, bytes: Vec<u8> },
}

pub struct Peripheral {
    provider: GattServiceProvider,
    tx: GattLocalCharacteristic,
    clients: Arc<Mutex<Vec<(String, GattSubscribedClient)>>>,
}

fn err(e: windows_core::Error) -> String {
    format!("{} ({:#x})", e.message(), e.code().0)
}

/// L'adaptateur Bluetooth par défaut sait-il jouer le rôle de périphérique ?
pub fn peripheral_supported() -> Result<bool, String> {
    let adapter = BluetoothAdapter::GetDefaultAsync().map_err(err)?.join().map_err(err)?;
    adapter.IsPeripheralRoleSupported().map_err(err)
}

pub fn parse_uuid(s: &str) -> Result<GUID, String> {
    GUID::try_from(s).map_err(|_| format!("UUID invalide : {s}"))
}

fn client_id(c: &GattSubscribedClient) -> String {
    c.Session()
        .and_then(|s| s.DeviceId())
        .and_then(|d| d.Id())
        .map(|h| h.to_string())
        .unwrap_or_default()
}

fn adv_name(s: i32) -> String {
    match s {
        0 => "Created".into(),
        1 => "Stopped".into(),
        2 => "Started".into(),
        3 => "Aborted".into(),
        4 => "StartedWithoutAllAdvertisementData".into(),
        n => format!("Status{n}"),
    }
}

fn buffer_bytes(buf: &IBuffer) -> windows_core::Result<Vec<u8>> {
    let len = buf.Length()? as usize;
    let mut v = vec![0u8; len];
    if len > 0 {
        DataReader::FromBuffer(buf)?.ReadBytes(&mut v)?;
    }
    Ok(v)
}

fn bytes_buffer(bytes: &[u8]) -> windows_core::Result<IBuffer> {
    let w = DataWriter::new()?;
    w.WriteBytes(bytes)?;
    w.DetachBuffer()
}

impl Peripheral {
    /// Crée le service et commence à le publier (connectable et découvrable).
    pub fn start<F>(service: GUID, rx: GUID, tx: GUID, on_event: F) -> Result<Self, String>
    where
        F: Fn(Event) + Send + Sync + 'static,
    {
        let on_event = Arc::new(on_event);
        let result = GattServiceProvider::CreateAsync(service).map_err(err)?.join().map_err(err)?;
        let provider = result.ServiceProvider().map_err(|e| {
            let code = result.Error().map(|c| c.0).unwrap_or(-1);
            format!("service GATT impossible (erreur Bluetooth {code}) : {}", err(e))
        })?;
        let local = provider.Service().map_err(err)?;

        // rx : écriture par le central
        let p = GattLocalCharacteristicParameters::new().map_err(err)?;
        p.SetCharacteristicProperties(GattCharacteristicProperties::Write).map_err(err)?;
        p.SetWriteProtectionLevel(GattProtectionLevel::Plain).map_err(err)?;
        p.SetUserDescription(&HSTRING::from("rx")).map_err(err)?;
        let rx_char = local
            .CreateCharacteristicAsync(rx, &p)
            .map_err(err)?
            .join()
            .map_err(err)?
            .Characteristic()
            .map_err(err)?;

        // tx : notification vers le central
        let p = GattLocalCharacteristicParameters::new().map_err(err)?;
        p.SetCharacteristicProperties(GattCharacteristicProperties::Notify).map_err(err)?;
        p.SetReadProtectionLevel(GattProtectionLevel::Plain).map_err(err)?;
        p.SetUserDescription(&HSTRING::from("tx")).map_err(err)?;
        let tx_char = local
            .CreateCharacteristicAsync(tx, &p)
            .map_err(err)?
            .join()
            .map_err(err)?
            .Characteristic()
            .map_err(err)?;

        let ev = on_event.clone();
        rx_char
            .WriteRequested(&TypedEventHandler::<GattLocalCharacteristic, GattWriteRequestedEventArgs>::new(
                move |_, args| {
                    let args = args.ok()?;
                    let deferral = args.GetDeferral()?;
                    let client = args
                        .Session()
                        .and_then(|s| s.DeviceId())
                        .and_then(|d| d.Id())
                        .map(|h| h.to_string())
                        .unwrap_or_default();
                    let req = args.GetRequestAsync()?.join()?;
                    let bytes = buffer_bytes(&req.Value()?)?;
                    if req.Option()? == GattWriteOption::WriteWithResponse {
                        req.Respond()?;
                    }
                    deferral.Complete()?;
                    ev(Event::Data { client, bytes });
                    Ok(())
                },
            ))
            .map_err(err)?;

        let clients: Arc<Mutex<Vec<(String, GattSubscribedClient)>>> = Arc::default();
        let ev = on_event.clone();
        let cl = clients.clone();
        tx_char
            .SubscribedClientsChanged(&TypedEventHandler::<GattLocalCharacteristic, IInspectable>::new(
                move |sender, _| {
                    let sender = sender.ok()?;
                    let list = sender.SubscribedClients()?;
                    let mut now = Vec::new();
                    for i in 0..list.Size()? {
                        let c = list.GetAt(i)?;
                        now.push((client_id(&c), c));
                    }
                    let mut known = cl.lock().unwrap();
                    for (id, c) in &now {
                        if !known.iter().any(|(k, _)| k == id) {
                            let max = c.MaxNotificationSize().unwrap_or(20);
                            ev(Event::Subscribed { client: id.clone(), max });
                        }
                    }
                    for (id, _) in known.iter() {
                        if !now.iter().any(|(k, _)| k == id) {
                            ev(Event::Unsubscribed { client: id.clone() });
                        }
                    }
                    *known = now;
                    Ok(())
                },
            ))
            .map_err(err)?;

        let ev = on_event.clone();
        provider
            .AdvertisementStatusChanged(&TypedEventHandler::<
                GattServiceProvider,
                GattServiceProviderAdvertisementStatusChangedEventArgs,
            >::new(move |_, args| {
                let args = args.ok()?;
                let status = args.Status()?;
                let e = args.Error().map(|e| e.0).unwrap_or(0);
                let name = adv_name(status.0);
                ev(Event::Advertising(if e == 0 { name } else { format!("{name} (erreur Bluetooth {e})") }));
                Ok(())
            }))
            .map_err(err)?;

        let adv = GattServiceProviderAdvertisingParameters::new().map_err(err)?;
        adv.SetIsConnectable(true).map_err(err)?;
        adv.SetIsDiscoverable(true).map_err(err)?;
        provider.StartAdvertisingWithParameters(&adv).map_err(err)?;

        Ok(Peripheral { provider, tx: tx_char, clients })
    }

    /// Taille max d'une notification pour ce client (None si plus abonné).
    pub fn max_notification(&self, client: &str) -> Option<u16> {
        let list = self.clients.lock().unwrap();
        list.iter().find(|(k, _)| k == client).and_then(|(_, c)| c.MaxNotificationSize().ok())
    }

    /// Envoie des octets à un client abonné (une notification, attendue jusqu'au bout).
    pub fn send(&self, client: &str, bytes: &[u8]) -> Result<(), String> {
        let c = {
            let list = self.clients.lock().unwrap();
            list.iter().find(|(k, _)| k == client).map(|(_, c)| c.clone())
        };
        let c = c.ok_or_else(|| "client non abonné".to_string())?;
        let buf = bytes_buffer(bytes).map_err(err)?;
        let r = self
            .tx
            .NotifyValueForSubscribedClientAsync(&buf, &c)
            .map_err(err)?
            .join()
            .map_err(err)?;
        let status = r.Status().map_err(err)?;
        if status.0 != 0 {
            return Err(format!("notification refusée ({status:?})"));
        }
        Ok(())
    }

    pub fn stop(&self) {
        let _ = self.provider.StopAdvertising();
    }
}

impl Drop for Peripheral {
    fn drop(&mut self) {
        self.stop();
    }
}
