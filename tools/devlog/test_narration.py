"""No network, credentials, or real credits required."""
import base64, io, json, tempfile, unittest
from pathlib import Path
from unittest.mock import patch, Mock
import film

class Narration(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name)
        self.work=self.root/'audio'
        self.work.mkdir()
        self.plan={'beats':[dict(kind='cold',voice='Did it work?'),dict(kind='end',voice='Finally!')]}
        self.voice=film.delivery(self.plan)

    def aligned(self,text):
        n=len(text)
        return dict(characters=list(text),character_start_times_seconds=[i*.05 for i in range(n)],
                    character_end_times_seconds=[(i+1)*.05 for i in range(n)])

    def test_no_downgrades_or_surprise_billing(self):
        with patch.object(film.urllib.request,'build_opener') as client:
            for mode,key,choice in [('preview','key','liam'),('narrate','','alice'),('narrate','key','fake')]:
                with self.assertRaises(ValueError):
                    film.render(self.plan,self.root,mode,key,choice)
            client.assert_not_called()
        self.assertFalse((self.root/'cut.mp4').exists())

    def test_v4_request_and_receipt_bound_to_voice_and_script(self):
        op=Mock()
        text='\n\n'.join(map(film.performance,self.plan['beats']))
        data=dict(audio_base64=base64.b64encode(b'audio').decode(),alignment=self.aligned(text))
        op.open.return_value=io.BytesIO(json.dumps(data).encode())
        with patch.object(film.urllib.request,'build_opener',return_value=op),patch.object(film,'audio_pcm',return_value=b'x'*144000):
            for _ in range(2):
                _,cuts,label=film.eleven(self.plan,self.work,'test',self.voice)
                self.assertEqual(label,'ElevenLabs v4')
                self.assertEqual(cuts[-1],3)
            with self.assertRaises(ValueError):film.eleven(self.plan,self.work,'test',film.VOICES['alice'])
            self.plan['beats'][0]['voice']='Different!'
            with self.assertRaises(ValueError):film.eleven(self.plan,self.work,'test',self.voice)
        op.open.assert_called_once()
        req=op.open.call_args.args[0]
        self.assertIn('/'+self.voice+'/with-timestamps',req.full_url)
        self.assertIn('[curious]',text)
        self.assertEqual(json.loads(req.data),dict(model_id='eleven_v4',text=text,voice_settings={'stability':.5,'similarity_boost':.75}))

    def test_unknown_billing_state_never_resends(self):
        op=Mock();op.open.side_effect=TimeoutError()
        with patch.object(film.urllib.request,'build_opener',return_value=op):
            with self.assertRaises(TimeoutError):film.eleven(self.plan,self.work,'test',self.voice)
            with self.assertRaises(FileExistsError):film.eleven(self.plan,self.work,'test',self.voice)
        op.open.assert_called_once()

    def test_alignment_has_no_spoken_cues(self):
        beats=self.plan['beats']
        for script in ['\n\n'.join(map(film.performance,beats)),'Did it work?  Finally!']:
            film.word_times(beats,self.aligned(script),3)
            self.assertEqual([w for b in beats for w,t in b['spoken']],['did','it','work','finally'])
        with self.assertRaises(ValueError):film.word_times(beats,self.aligned('Another script.'),3)

    def test_legacy_receipts_do_not_become_v4(self):
        (self.root/'voice-timing.json').write_text('{"audio_base64":"old"}')
        with patch.object(film.urllib.request,'build_opener') as op:
            with self.assertRaises(ValueError):film.eleven(self.plan,self.work,'test',self.voice)
            op.return_value.open.assert_not_called()

    def test_all_lengths_styles_and_limits(self):
        for length,(duration,cap) in film.PRESETS.items():
            for style,choice in [('mixed','george' if duration>=480 else 'liam'),('technical','alice'),('playful','laura'),('studio','george')]:
                plan=film.director(dict(title='Camera',tasks=[],length=length,style=style,dialogue=['A question? '*10]*159))
                self.assertEqual(film.delivery(plan),film.VOICES[choice])
                texts=['\n\n'.join(map(film.performance,group)) for group in film.batches(plan)]
                self.assertLessEqual(sum(map(len,texts)),cap)
                self.assertLessEqual(max(map(len,texts)),1600)
                self.assertTrue(plan['beats'][0]['delivery'])
        self.plan.update(cap=25,target=45)
        with patch.object(film,'eleven') as call:
            with self.assertRaises(ValueError):film.timed_audio(self.plan,self.work,'narrate','test',self.voice)
            call.assert_not_called()

    def test_setback_then_payoff(self):
        beats=[dict(voice=v,kind=k) for v,k in [('What now?','cold'),('I tried it.','notes'),('The check failed.','chapter'),('One more try.','notes'),('It worked!','motion'),('Done.','end')]]
        film.delivery({'beats':beats},'laura')
        self.assertEqual([beats[i]['delivery'] for i in (0,2,4)],['curious','concerned','relieved'])

    def test_setup_and_callback_are_intact_and_stage_directions_are_private(self):
        for label in ['Save item','Camera','Jump','Dependency graph','Game inputs','Piano','Network']:
            p=film.director(dict(title=label,tasks=[dict(title=label,status='done')],length='short'))
            self.assertTrue(p['beats'][0]['voice'].endswith('One sentence. Easy.'))
            self.assertIn('one sentence',p['beats'][-1]['voice'])
        p=film.director(dict(title='Sound',tasks=[],dialogue=['[shouting] Where did the music go?']))
        film.delivery(p)
        self.assertEqual(film.performance(p['beats'][0]),'[curious] Where did the music go?')
        self.assertNotIn('one sentence',p['beats'][-1]['voice'])
