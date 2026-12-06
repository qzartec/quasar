use super::*;
use ironrdp_core::encode_vec;
use pdu::FormatDataResponse;

#[derive(Debug, Default)]
struct TestClipboard {
    initial_reads: usize,
    formats: Vec<ClipboardFormat>,
    requests: Vec<ClipboardFormatId>,
    responses: Vec<Vec<u8>>,
    file_requests: Vec<u32>,
}

impl AsAny for TestClipboard {
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn core::any::Any {
        self
    }
}

impl CliprdrBackend for TestClipboard {
    fn temporary_directory(&self) -> &str {
        ".cliprdr"
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED
            | ClipboardGeneralCapabilityFlags::CAN_LOCK_CLIPDATA
    }

    fn on_ready(&mut self) {}
    fn on_request_format_list(&mut self) {
        self.initial_reads += 1;
    }
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        self.formats = formats.to_vec();
    }
    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        self.requests.push(request.format);
    }
    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        self.responses.push(response.data().to_vec());
    }
    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        self.file_requests.push(request.stream_id);
    }
    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}

fn receive(channel: &mut CliprdrClient, pdu: ClipboardPdu<'_>) -> Vec<SvcMessage> {
    channel.process(&encode_vec(&pdu).unwrap()).unwrap()
}

fn initialized(policy: ClipboardPolicy) -> CliprdrClient {
    let mut channel = CliprdrClient::new(Box::<TestClipboard>::default()).with_policy(policy);
    let messages = receive(&mut channel, ClipboardPdu::MonitorReady);
    let backend = channel.downcast_backend::<TestClipboard>().unwrap();
    if policy.to_server {
        assert_eq!(backend.initial_reads, 1);
        let _: Vec<SvcMessage> = channel.initiate_copy(&[]).unwrap().into();
    } else {
        assert_eq!(backend.initial_reads, 0);
        assert_eq!(messages.len(), 3);
    }
    receive(
        &mut channel,
        ClipboardPdu::FormatListResponse(FormatListResponse::Ok),
    );
    assert!(channel.is_ready());
    channel
}

fn formats() -> Vec<ClipboardFormat> {
    vec![
        ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT),
        ClipboardFormat::new(ClipboardFormatId::CF_DIB),
        ClipboardFormat::new(ClipboardFormatId(0xc101)).with_name(ClipboardFormatName::FILE_LIST),
    ]
}

#[test]
fn receive_only_discards_local_offers_and_answers_requests_with_failure() {
    let mut channel = initialized(ClipboardPolicy {
        to_server: false,
        ..Default::default()
    });
    let offers: Vec<_> = channel.initiate_copy(&formats()).unwrap().into();
    assert!(offers.is_empty());
    receive(
        &mut channel,
        ClipboardPdu::FormatList(FormatList::new_unicode(&formats(), true).unwrap()),
    );
    assert_eq!(
        channel.downcast_backend::<TestClipboard>().unwrap().formats,
        formats()
    );
    let request = FormatDataRequest {
        format: ClipboardFormatId::CF_UNICODETEXT,
    };
    let bytes = receive(&mut channel, ClipboardPdu::FormatDataRequest(request))[0]
        .encode_unframed_pdu()
        .unwrap();
    assert!(
        matches!(decode(&bytes).unwrap(), ClipboardPdu::FormatDataResponse(reply) if reply.is_error())
    );
    assert!(
        channel
            .downcast_backend::<TestClipboard>()
            .unwrap()
            .requests
            .is_empty()
    );
}

#[test]
fn send_only_returns_format_responses_in_request_order() {
    let mut channel = initialized(ClipboardPolicy {
        from_server: false,
        images: false,
        files: false,
        ..Default::default()
    });
    receive(
        &mut channel,
        ClipboardPdu::FormatList(FormatList::new_unicode(&formats(), true).unwrap()),
    );
    assert!(
        channel
            .downcast_backend::<TestClipboard>()
            .unwrap()
            .formats
            .is_empty()
    );
    let offers: Vec<_> = channel.initiate_copy(&formats()).unwrap().into();
    let bytes = offers[0].encode_unframed_pdu().unwrap();
    let ClipboardPdu::FormatList(list) = decode(&bytes).unwrap() else {
        panic!("expected format list")
    };
    assert_eq!(list.get_formats(true).unwrap(), formats()[..1]);
    for format in [ClipboardFormatId::CF_UNICODETEXT, ClipboardFormatId::CF_DIB] {
        assert!(
            receive(
                &mut channel,
                ClipboardPdu::FormatDataRequest(FormatDataRequest { format })
            )
            .is_empty()
        );
    }
    assert_eq!(
        channel
            .downcast_backend::<TestClipboard>()
            .unwrap()
            .requests,
        [ClipboardFormatId::CF_UNICODETEXT]
    );
    let responses: Vec<_> = channel
        .submit_format_data(OwnedFormatDataResponse::new_data(vec![42]))
        .unwrap()
        .into();
    let first = responses[0].encode_unframed_pdu().unwrap();
    let second = responses[1].encode_unframed_pdu().unwrap();
    assert!(
        matches!(decode(&first).unwrap(), ClipboardPdu::FormatDataResponse(reply) if reply.data() == [42])
    );
    assert!(
        matches!(decode(&second).unwrap(), ClipboardPdu::FormatDataResponse(reply) if reply.is_error())
    );
}

#[test]
fn image_only_filters_remote_formats_and_file_streams() {
    let mut channel = initialized(ClipboardPolicy {
        text: false,
        files: false,
        ..Default::default()
    });
    let request = FileContentsRequest {
        stream_id: 27,
        index: 0,
        flags: FileContentsFlags::SIZE,
        position: 0,
        requested_size: 8,
        data_id: None,
    };
    let messages = receive(&mut channel, ClipboardPdu::FileContentsRequest(request));
    let bytes = messages[0].encode_unframed_pdu().unwrap();
    assert!(
        matches!(decode(&bytes).unwrap(), ClipboardPdu::FileContentsResponse(reply) if reply.is_error() && reply.stream_id() == 27)
    );
    assert!(
        channel
            .downcast_backend::<TestClipboard>()
            .unwrap()
            .file_requests
            .is_empty()
    );
    let formats = formats();
    let replies = receive(
        &mut channel,
        ClipboardPdu::FormatList(FormatList::new_unicode(&formats, true).unwrap()),
    );
    assert_eq!(
        replies.len(),
        1,
        "disabled file lists must not trigger a lock"
    );
    assert_eq!(
        channel.downcast_backend::<TestClipboard>().unwrap().formats,
        formats[1..2]
    );
    let text: Vec<_> = channel.initiate_paste(formats[0].id()).unwrap().into();
    let image: Vec<_> = channel.initiate_paste(formats[1].id()).unwrap().into();
    assert!(text.is_empty());
    assert_eq!(image.len(), 1);
    receive(
        &mut channel,
        ClipboardPdu::FormatDataResponse(OwnedFormatDataResponse::new_data(vec![1, 2, 3])),
    );
    assert_eq!(
        channel
            .downcast_backend::<TestClipboard>()
            .unwrap()
            .responses,
        [vec![], vec![1, 2, 3]]
    );
}

#[test]
fn backend_format_failure_releases_queue_for_the_following_copy() {
    let mut channel = initialized(ClipboardPolicy { images: false, ..Default::default() });
    let text = ClipboardFormatId::CF_UNICODETEXT;
    let _: Vec<SvcMessage> = channel.initiate_copy(&[ClipboardFormat::new(text)]).unwrap().into();
    for _ in 0..2 {
        assert!(receive(
            &mut channel,
            ClipboardPdu::FormatDataRequest(FormatDataRequest { format: text }),
        ).is_empty());
    }
    assert_eq!(channel.pending_local_replies.len(), 2);
    let failed: Vec<_> = channel.submit_format_data(OwnedFormatDataResponse::new_error()).unwrap().into();
    assert_eq!(failed.len(), 1);
    assert_eq!(channel.pending_local_replies.len(), 1);
    let failed = failed[0].encode_unframed_pdu().unwrap();
    assert!(matches!(decode(&failed).unwrap(), ClipboardPdu::FormatDataResponse(reply) if reply.is_error()));

    let next: Vec<_> = channel.submit_format_data(OwnedFormatDataResponse::new_data(vec![42])).unwrap().into();
    assert_eq!(next.len(), 1);
    assert!(channel.pending_local_replies.is_empty());
    let next = next[0].encode_unframed_pdu().unwrap();
    assert!(matches!(decode(&next).unwrap(), ClipboardPdu::FormatDataResponse(reply) if !reply.is_error() && reply.data() == [42]));
}

#[test]
fn file_copy_accepts_259_utf16_units_and_skips_260() {
    let mut channel = initialized(ClipboardPolicy::default());
    let fitting = format!("{}\u{1f600}", "a".repeat(257));
    let too_long = format!("{}\u{1f600}", "b".repeat(258));
    assert_eq!(fitting.encode_utf16().count(), 259);
    assert_eq!(too_long.encode_utf16().count(), 260);
    let _: Vec<SvcMessage> = channel.initiate_file_copy(vec![
        FileDescriptor::new(&fitting),
        FileDescriptor::new(&too_long),
        FileDescriptor::new("folder-relative")
            .with_relative_path("x".repeat(256)),
    ]).unwrap().into();
    let list = &channel.local_file_list.as_ref().unwrap().files;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, fitting);
}

#[test]
fn file_only_advertises_relative_names_and_serves_bytes_on_the_file_stream() {
    let mut channel = initialized(ClipboardPolicy {
        text: false,
        images: false,
        ..Default::default()
    });
    let files = vec![
        FileDescriptor::new("файл.txt")
            .with_file_size(3)
            .with_relative_path("папка"),
    ];
    let offers: Vec<_> = channel.initiate_file_copy(files).unwrap().into();
    let bytes = offers.last().unwrap().encode_unframed_pdu().unwrap();
    let ClipboardPdu::FormatList(list) = decode(&bytes).unwrap() else {
        panic!("expected format list")
    };
    let formats = list.get_formats(true).unwrap();
    assert_eq!(formats[0].name(), Some(&ClipboardFormatName::FILE_LIST));
    let request = ClipboardPdu::FormatDataRequest(FormatDataRequest {
        format: formats[0].id(),
    });
    let bytes = receive(&mut channel, request)[0]
        .encode_unframed_pdu()
        .unwrap();
    let ClipboardPdu::FormatDataResponse(reply) = decode(&bytes).unwrap() else {
        panic!("expected file list")
    };
    let list = reply.to_file_list().unwrap();
    assert_eq!(list.files[0].name, "папка\\файл.txt");
    let request = ClipboardPdu::FileContentsRequest(FileContentsRequest {
        stream_id: 35,
        index: 0,
        flags: FileContentsFlags::RANGE,
        position: 0,
        requested_size: 3,
        data_id: None,
    });
    assert!(receive(&mut channel, request).is_empty());
    assert_eq!(
        channel
            .downcast_backend::<TestClipboard>()
            .unwrap()
            .file_requests,
        [35]
    );
    let messages: Vec<_> = channel
        .submit_file_contents(FileContentsResponse::new_data_response(35, vec![1, 2, 3]))
        .unwrap()
        .into();
    let bytes = messages[0].encode_unframed_pdu().unwrap();
    assert!(
        matches!(decode(&bytes).unwrap(), ClipboardPdu::FileContentsResponse(reply) if reply.stream_id() == 35 && reply.data() == [1, 2, 3])
    );
}
