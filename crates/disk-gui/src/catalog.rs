//! Desktop string catalog. Device-provided text remains in the device's original form.
#[derive(Clone, Copy)]
pub struct Catalog {
    portuguese: bool,
}

impl Catalog {
    pub fn environment() -> Self {
        let language = ["OXIDEDISK_LANG", "LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty())
            .unwrap_or_default();
        Self::from_locale(&language)
    }

    pub fn from_locale(locale: &str) -> Self {
        Self {
            portuguese: locale.eq_ignore_ascii_case("pt")
                || locale.to_ascii_lowercase().starts_with("pt_")
                || locale.to_ascii_lowercase().starts_with("pt-"),
        }
    }

    pub fn text(self, english: &str) -> &str {
        if !self.portuguese {
            return english;
        }
        match english {
            "Benchmark" => "Desempenho",
            "File benchmark" => "Teste de desempenho com arquivo",
            "Choose a writable folder. Every workload uses a temporary file; read tests initialize that file first." => {
                "Escolha uma pasta gravável. Cada teste usa um arquivo temporário. Os testes de leitura inicializam esse arquivo antes da medição."
            }
            "Sequential read" => "Leitura sequencial",
            "Sequential write" => "Gravação sequencial",
            "Random read" => "Leitura aleatória",
            "Random write" => "Gravação aleatória",
            "Workload" => "Carga de trabalho",
            "File size (MiB)" => "Tamanho do arquivo (MiB)",
            "Queue depth" => "Profundidade da fila",
            "Duration (seconds)" => "Duração (segundos)",
            "Choose folder and run" => "Escolher pasta e executar",
            "Choose a benchmark folder" => "Escolher pasta para o teste",
            "Choose a local folder" => "Escolha uma pasta local",
            "Load benchmark history" => "Carregar histórico de desempenho",
            "Loading benchmark history…" => "Carregando histórico de desempenho…",
            "Running benchmark…" => "Medindo desempenho…",
            "Benchmark finished" => "Medição concluída",
            "Latest result" => "Resultado mais recente",
            "Mean latency" => "Latência média",
            "Unable to save or load benchmark history." => {
                "Não foi possível salvar ou carregar o histórico de desempenho."
            }
            "Benchmark history" => "Histórico de desempenho",
            "Use authorized system diagnostics" => "Usar diagnósticos autorizados pelo sistema",
            "Sort attributes" => "Ordenar atributos",
            "Test type" => "Tipo de teste",
            "Operation progress" => "Progresso da operação",
            "Diagnostic worker stopped unexpectedly." => {
                "O processo de diagnóstico parou inesperadamente."
            }
            "Device self-test finished. See firmware history for the outcome." => {
                "O autoteste terminou. Consulte o histórico do firmware para ver o resultado."
            }
            "Scan finished" => "Análise concluída",
            "Scan stopped" => "Análise parada",
            "Scan timed out" => "Tempo limite da análise atingido",
            "Scan interrupted" => "Análise interrompida",
            "Threshold changes apply to the next inspection." => {
                "Os novos limites são aplicados na próxima inspeção."
            }
            "Devices" => "Dispositivos",
            "Refresh devices" => "Atualizar dispositivos",
            "Refresh inspection" => "Atualizar inspeção",
            "Inspect" => "Inspecionar",
            "Select a device" => "Selecione um dispositivo",
            "Select a disk to view its inventory and inspect its health." => {
                "Selecione um disco para ver seus dados e inspecionar sua saúde."
            }
            "Dashboard" => "Painel",
            "Device information" => "Informações do dispositivo",
            "SMART attributes" => "Atributos SMART",
            "Error logs" => "Registros de erros",
            "Self-tests" => "Autotestes",
            "Surface analysis" => "Análise de superfície",
            "History" => "Histórico",
            "Alerts" => "Alertas",
            "Settings" => "Configurações",
            "Reports" => "Relatórios",
            "Health" => "Saúde",
            "Temperature" => "Temperatura",
            "Capacity" => "Capacidade",
            "Used space" => "Espaço utilizado",
            "Collection" => "Coleta",
            "Complete" => "Completa",
            "Partial" => "Parcial",
            "Unavailable" => "Indisponível",
            "Healthy" => "Saudável",
            "Warning" => "Atenção",
            "Degraded" => "Degradado",
            "Critical" => "Crítico",
            "Failed" => "Falhou",
            "Unknown" => "Desconhecido",
            "Unsupported" => "Sem suporte",
            "Passed" => "Aprovado",
            "In progress" => "Em execução",
            "High" => "Alta",
            "Medium" => "Média",
            "Low" => "Baixa",
            "Confidence" => "Confiança",
            "No findings in this inspection" => "Nenhuma ocorrência nesta inspeção",
            "Recommendations" => "Recomendações",
            "Back up important data" => "Faça backup dos dados importantes",
            "Replace the drive" => "Substitua a unidade",
            "Inspect the cable and connections" => "Inspecione o cabo e as conexões",
            "Continue monitoring" => "Continue monitorando",
            "Inspect cooling" => "Inspecione a refrigeração",
            "Run additional diagnostics" => "Execute diagnósticos adicionais",
            "Consider professional data recovery" => {
                "Considere a recuperação profissional de dados"
            }
            "Identity" => "Identidade",
            "Device path" => "Caminho do dispositivo",
            "Identifier" => "Identificador",
            "Manufacturer" => "Fabricante",
            "Model" => "Modelo",
            "Serial number" => "Número de série",
            "Firmware" => "Firmware",
            "Transport" => "Transporte",
            "Logical sector" => "Setor lógico",
            "Physical sector" => "Setor físico",
            "Rotation speed" => "Velocidade de rotação",
            "Negotiated speed" => "Velocidade negociada",
            "Partition table" => "Tabela de partições",
            "Mount points" => "Pontos de montagem",
            "Read only" => "Somente leitura",
            "Read and write" => "Leitura e gravação",
            "Access" => "Acesso",
            "Name" => "Nome",
            "Raw" => "Bruto",
            "Normalized" => "Normalizado",
            "Worst" => "Pior",
            "Threshold" => "Limite",
            "Previous" => "Anterior",
            "Trend" => "Tendência",
            "Severity" => "Gravidade",
            "Search name or attribute ID" => "Buscar por nome ou ID do atributo",
            "All severities" => "Todas as gravidades",
            "No finding" => "Sem ocorrência",
            "Attribute details" => "Detalhes do atributo",
            "Select an attribute to see its interpretation." => {
                "Selecione um atributo para ver sua interpretação."
            }
            "Vendor-specific interpretation is unavailable." => {
                "A interpretação específica do fabricante está indisponível."
            }
            "Increased" => "Aumentou",
            "Decreased" => "Diminuiu",
            "Unchanged" => "Sem alteração",
            "No attribute data is available." => "Sem dados de atributos.",
            "No error log was collected." => "Nenhum registro de erros foi coletado.",
            "Device error log" => "Registro de erros do dispositivo",
            "Firmware test history" => "Histórico de testes do firmware",
            "Outcome" => "Resultado",
            "First error LBA" => "LBA do primeiro erro",
            "Power-on hours" => "Horas em funcionamento",
            "Aborted" => "Abortado",
            "Interrupted" => "Interrompido",
            "Read failure" => "Falha de leitura",
            "Electrical failure" => "Falha elétrica",
            "Mechanical failure" => "Falha mecânica",
            "Other failure" => "Outra falha",
            "No firmware test history was collected." => {
                "Nenhum histórico de testes do firmware foi coletado."
            }
            "Start test" => "Iniciar teste",
            "Cancel test" => "Cancelar teste",
            "Short" => "Curto",
            "Extended" => "Estendido",
            "Conveyance" => "Transporte",
            "Selective" => "Seletivo",
            "Offline" => "Offline",
            "First LBA" => "Primeiro LBA",
            "Last LBA" => "Último LBA",
            "Test command accepted." => "Comando de teste aceito.",
            "Estimated duration" => "Duração estimada",
            "Abort requested." => "Cancelamento solicitado.",
            "No controllable tests were confirmed for this device." => {
                "Nenhum teste controlável foi confirmado para este dispositivo."
            }
            "Wait for the active test to finish or cancel it if supported." => {
                "Aguarde o término do teste ou cancele-o se houver suporte."
            }
            "Start read-only scan" => "Iniciar leitura da superfície",
            "Stop scan" => "Parar análise",
            "Block size (KiB)" => "Tamanho do bloco (KiB)",
            "Starting LBA" => "LBA inicial",
            "Sector count" => "Número de setores",
            "To end of device" => "Até o fim do dispositivo",
            "Logical block addresses, not physical platter positions." => {
                "Endereços de blocos lógicos. A posição física no disco pode ser diferente."
            }
            "Read" => "Lido",
            "Slow" => "Lento",
            "Delayed" => "Muito lento",
            "Untested" => "Não testado",
            "Cancel" => "Cancelar",
            "Continue" => "Continuar",
            "Device is critically unhealthy" => "A saúde do dispositivo é crítica",
            "Back up important data before adding diagnostic load to this device." => {
                "Faça backup dos dados importantes antes de aumentar a carga de diagnóstico."
            }
            "Refreshing devices…" => "Atualizando dispositivos…",
            "Inspecting device…" => "Inspecionando dispositivo…",
            "Sending self-test command…" => "Enviando comando de autoteste…",
            "Surface scan in progress…" => "Análise de superfície em execução…",
            "No devices found" => "Nenhum dispositivo encontrado",
            "No inspection yet" => "Sem inspeção",
            "Ready" => "Pronto",
            "Save JSON report" => "Salvar relatório JSON",
            "Save scan report" => "Salvar relatório da análise",
            "Save" => "Salvar",
            "Report saved" => "Relatório salvo",
            "Reports may contain serial numbers and other device identifiers." => {
                "Relatórios podem conter números de série e outros identificadores."
            }
            "Monitoring and session history" => "Histórico de monitoramento e sessão",
            "Unable to read monitoring history." => {
                "Não foi possível ler o histórico de monitoramento."
            }
            "History from this session" => "Histórico desta sessão",
            "Collect multiple inspections to plot a trend." => {
                "Colete várias inspeções para exibir uma tendência."
            }
            "Pending sectors" => "Setores pendentes",
            "Reallocated sectors" => "Setores realocados",
            "Uncorrectable sectors" => "Setores incorrigíveis",
            "Endurance used" => "Endurance utilizada",
            "Theme" => "Tema",
            "System" => "Sistema",
            "Light" => "Claro",
            "Dark" => "Escuro",
            "Temperature warning (°C)" => "Alerta de temperatura (°C)",
            "Endurance warning (%)" => "Alerta de endurance (%)",
            "Current device findings" => "Ocorrências atuais do dispositivo",
            "Diagnostic messages" => "Mensagens de diagnóstico",
            "Inspect to collect SMART data." => "Inspecione para coletar dados SMART.",
            "Invalid logical block range." => "Intervalo de blocos lógicos inválido.",
            "No scan report yet." => "Sem relatório de análise.",
            "OxideDisk must run as a regular user." => "Execute o OxideDisk como usuário comum.",
            _ => english,
        }
    }
}
