#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Ru,
    En,
    De,
    Es,
    Fr,
    Zh,
}

impl Lang {
    pub fn from_code(code: &str) -> Option<Self> {
        let lower = code.trim().to_ascii_lowercase();
        let prefix = lower.split(['-', '_']).next().unwrap_or("");
        match prefix {
            "ru" => Some(Self::Ru),
            "en" => Some(Self::En),
            "de" => Some(Self::De),
            "es" => Some(Self::Es),
            "fr" => Some(Self::Fr),
            "zh" => Some(Self::Zh),
            _ => None,
        }
    }

    #[cfg(windows)]
    fn from_primary_lang_id(primary: u16) -> Self {
        match primary {
            0x19 => Self::Ru,
            0x07 => Self::De,
            0x0A => Self::Es,
            0x0C => Self::Fr,
            0x04 => Self::Zh,
            _ => Self::En,
        }
    }

    #[cfg(windows)]
    pub fn detect_system() -> Self {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        // SAFETY: Win32 GetUserDefaultUILanguage takes no pointers and returns a LANGID.
        let primary = unsafe { GetUserDefaultUILanguage() } & 0x03FF;
        Self::from_primary_lang_id(primary)
    }

    #[cfg(not(windows))]
    pub fn detect_system() -> Self {
        Self::En
    }
}

pub struct Strings {
    pub setup_title: &'static str,
    pub update_title: &'static str,
    pub uninstall_title: &'static str,
    pub install_dir_label: &'static str,
    pub browse_btn: &'static str,
    pub browse_prompt: &'static str,
    pub start_menu_shortcut: &'static str,
    pub desktop_shortcut: &'static str,
    pub launch_after_install: &'static str,
    pub install_btn: &'static str,
    pub update_btn: &'static str,
    pub cancel_btn: &'static str,
    pub finish_btn: &'static str,
    pub close_btn: &'static str,
    pub step_wait: &'static str,
    pub step_verify: &'static str,
    pub step_backup: &'static str,
    pub step_install: &'static str,
    pub step_launch: &'static str,
    pub step_finish: &'static str,
    pub rollback_status: &'static str,
    pub notice_wait: &'static str,
    pub install_complete: &'static str,
    pub install_failed: &'static str,
    pub uninstall_confirm: &'static str,
    pub uninstall_done: &'static str,
    pub uninstall_failed: &'static str,
}

pub fn strings(lang: Lang) -> &'static Strings {
    match lang {
        Lang::Ru => &RU,
        Lang::En => &EN,
        Lang::De => &DE,
        Lang::Es => &ES,
        Lang::Fr => &FR,
        Lang::Zh => &ZH,
    }
}

static RU: Strings = Strings {
    setup_title: "Установка QUASAR Terminal",
    update_title: "Обновление QUASAR Terminal",
    uninstall_title: "Удаление QUASAR Terminal",
    install_dir_label: "Папка установки:",
    browse_btn: "Обзор...",
    browse_prompt: "Выберите папку для установки QUASAR Terminal",
    start_menu_shortcut: "Создать ярлык в меню «Пуск»",
    desktop_shortcut: "Создать ярлык на Рабочем столе",
    launch_after_install: "Запустить QUASAR после установки",
    install_btn: "Установить",
    update_btn: "Обновить",
    cancel_btn: "Отмена",
    finish_btn: "Готово",
    close_btn: "Закрыть",
    step_wait: "Завершение работы QUASAR...",
    step_verify: "Проверка целостности пакета...",
    step_backup: "Создание резервной копии текущей версии...",
    step_install: "Установка файлов приложения...",
    step_launch: "Запуск QUASAR Terminal...",
    step_finish: "Завершение установки...",
    rollback_status: "Ошибка установки — откат изменений...",
    notice_wait: "Не выключайте компьютер до завершения установки.",
    install_complete: "Установка QUASAR Terminal успешно завершена.",
    install_failed: "Не удалось установить QUASAR Terminal.",
    uninstall_confirm: "Удалить QUASAR Terminal? Профиль пользователя, подключения и хранилище паролей останутся нетронутыми.",
    uninstall_done: "QUASAR Terminal успешно удалён.",
    uninstall_failed: "Не удалось удалить QUASAR Terminal.",
};

static EN: Strings = Strings {
    setup_title: "QUASAR Terminal Setup",
    update_title: "QUASAR Terminal Update",
    uninstall_title: "Uninstall QUASAR Terminal",
    install_dir_label: "Installation folder:",
    browse_btn: "Browse...",
    browse_prompt: "Select the installation folder for QUASAR Terminal",
    start_menu_shortcut: "Create Start Menu shortcut",
    desktop_shortcut: "Create Desktop shortcut",
    launch_after_install: "Launch QUASAR after installation",
    install_btn: "Install",
    update_btn: "Update",
    cancel_btn: "Cancel",
    finish_btn: "Finish",
    close_btn: "Close",
    step_wait: "Waiting for QUASAR to close...",
    step_verify: "Verifying package integrity...",
    step_backup: "Backing up current version...",
    step_install: "Installing application files...",
    step_launch: "Launching QUASAR Terminal...",
    step_finish: "Finishing installation...",
    rollback_status: "Installation failed — rolling back changes...",
    notice_wait: "Do not turn off your computer until installation finishes.",
    install_complete: "QUASAR Terminal has been installed successfully.",
    install_failed: "Failed to install QUASAR Terminal.",
    uninstall_confirm: "Uninstall QUASAR Terminal? Your user profile, saved connections, and password vault will not be removed.",
    uninstall_done: "QUASAR Terminal has been uninstalled.",
    uninstall_failed: "Failed to uninstall QUASAR Terminal.",
};

static DE: Strings = Strings {
    setup_title: "QUASAR Terminal Installation",
    update_title: "QUASAR Terminal Aktualisierung",
    uninstall_title: "QUASAR Terminal deinstallieren",
    install_dir_label: "Installationsordner:",
    browse_btn: "Durchsuchen...",
    browse_prompt: "Installationsordner für QUASAR Terminal auswählen",
    start_menu_shortcut: "Verknüpfung im Startmenü erstellen",
    desktop_shortcut: "Verknüpfung auf dem Desktop erstellen",
    launch_after_install: "QUASAR nach der Installation starten",
    install_btn: "Installieren",
    update_btn: "Aktualisieren",
    cancel_btn: "Abbrechen",
    finish_btn: "Fertigstellen",
    close_btn: "Schließen",
    step_wait: "Warten auf das Beenden von QUASAR...",
    step_verify: "Paketintegrität wird geprüft...",
    step_backup: "Aktuelle Version wird gesichert...",
    step_install: "Anwendungsdateien werden installiert...",
    step_launch: "QUASAR Terminal wird gestartet...",
    step_finish: "Installation wird abgeschlossen...",
    rollback_status: "Installation fehlgeschlagen — Änderungen werden rückgängig gemacht...",
    notice_wait: "Schalten Sie den Computer nicht aus, bis die Installation abgeschlossen ist.",
    install_complete: "QUASAR Terminal wurde erfolgreich installiert.",
    install_failed: "QUASAR Terminal konnte nicht installiert werden.",
    uninstall_confirm: "QUASAR Terminal deinstallieren? Ihr Benutzerprofil, gespeicherte Verbindungen und der Passwort-Tresor bleiben erhalten.",
    uninstall_done: "QUASAR Terminal wurde deinstalliert.",
    uninstall_failed: "QUASAR Terminal konnte nicht deinstalliert werden.",
};

static ES: Strings = Strings {
    setup_title: "Instalación de QUASAR Terminal",
    update_title: "Actualización de QUASAR Terminal",
    uninstall_title: "Desinstalar QUASAR Terminal",
    install_dir_label: "Carpeta de instalación:",
    browse_btn: "Examinar...",
    browse_prompt: "Seleccione la carpeta de instalación de QUASAR Terminal",
    start_menu_shortcut: "Crear acceso directo en el menú Inicio",
    desktop_shortcut: "Crear acceso directo en el Escritorio",
    launch_after_install: "Iniciar QUASAR al finalizar",
    install_btn: "Instalar",
    update_btn: "Actualizar",
    cancel_btn: "Cancelar",
    finish_btn: "Finalizar",
    close_btn: "Cerrar",
    step_wait: "Esperando a que se cierre QUASAR...",
    step_verify: "Verificando la integridad del paquete...",
    step_backup: "Creando copia de seguridad de la versión actual...",
    step_install: "Instalando archivos de la aplicación...",
    step_launch: "Iniciando QUASAR Terminal...",
    step_finish: "Finalizando la instalación...",
    rollback_status: "Error de instalación — revirtiendo cambios...",
    notice_wait: "No apague el equipo hasta que finalice la instalación.",
    install_complete: "QUASAR Terminal se ha instalado correctamente.",
    install_failed: "No se pudo instalar QUASAR Terminal.",
    uninstall_confirm: "¿Desinstalar QUASAR Terminal? Su perfil de usuario, conexiones guardadas y bóveda de contraseñas no se eliminarán.",
    uninstall_done: "QUASAR Terminal se ha desinstalado.",
    uninstall_failed: "No se pudo desinstalar QUASAR Terminal.",
};

static FR: Strings = Strings {
    setup_title: "Installation de QUASAR Terminal",
    update_title: "Mise à jour de QUASAR Terminal",
    uninstall_title: "Désinstaller QUASAR Terminal",
    install_dir_label: "Dossier d’installation :",
    browse_btn: "Parcourir...",
    browse_prompt: "Sélectionnez le dossier d’installation de QUASAR Terminal",
    start_menu_shortcut: "Créer un raccourci dans le menu Démarrer",
    desktop_shortcut: "Créer un raccourci sur le Bureau",
    launch_after_install: "Lancer QUASAR après l’installation",
    install_btn: "Installer",
    update_btn: "Mettre à jour",
    cancel_btn: "Annuler",
    finish_btn: "Terminer",
    close_btn: "Fermer",
    step_wait: "En attente de la fermeture de QUASAR...",
    step_verify: "Vérification de l’intégrité du paquet...",
    step_backup: "Sauvegarde de la version actuelle...",
    step_install: "Installation des fichiers de l’application...",
    step_launch: "Lancement de QUASAR Terminal...",
    step_finish: "Finalisation de l’installation...",
    rollback_status: "Échec de l’installation — annulation des modifications...",
    notice_wait: "N’éteignez pas votre ordinateur avant la fin de l’installation.",
    install_complete: "QUASAR Terminal a été installé avec succès.",
    install_failed: "Échec de l’installation de QUASAR Terminal.",
    uninstall_confirm: "Désinstaller QUASAR Terminal ? Votre profil utilisateur, vos connexions enregistrées et votre coffre-fort resteront intacts.",
    uninstall_done: "QUASAR Terminal a été désinstallé.",
    uninstall_failed: "Échec de la désinstallation de QUASAR Terminal.",
};

static ZH: Strings = Strings {
    setup_title: "QUASAR Terminal 安装程序",
    update_title: "QUASAR Terminal 更新",
    uninstall_title: "卸载 QUASAR Terminal",
    install_dir_label: "安装目录：",
    browse_btn: "浏览...",
    browse_prompt: "选择 QUASAR Terminal 的安装目录",
    start_menu_shortcut: "在开始菜单创建快捷方式",
    desktop_shortcut: "在桌面创建快捷方式",
    launch_after_install: "安装完成后启动 QUASAR",
    install_btn: "安装",
    update_btn: "更新",
    cancel_btn: "取消",
    finish_btn: "完成",
    close_btn: "关闭",
    step_wait: "正在等待 QUASAR 关闭...",
    step_verify: "正在验证安装包完整性...",
    step_backup: "正在备份当前版本...",
    step_install: "正在安装程序文件...",
    step_launch: "正在启动 QUASAR Terminal...",
    step_finish: "正在完成安装...",
    rollback_status: "安装失败 — 正在回滚更改...",
    notice_wait: "在安装完成之前请勿关闭计算机。",
    install_complete: "QUASAR Terminal 已成功安装。",
    install_failed: "无法安装 QUASAR Terminal。",
    uninstall_confirm: "确定要卸载 QUASAR Terminal 吗？您的用户配置、已保存连接和密码库将保留。",
    uninstall_done: "QUASAR Terminal 已卸载。",
    uninstall_failed: "无法卸载 QUASAR Terminal。",
};


